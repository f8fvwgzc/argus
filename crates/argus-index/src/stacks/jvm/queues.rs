//! Queues and topics: the listeners and templates of Spring for Kafka, RabbitMQ,
//! JMS and SQS, and Kafka's own client.

use super::scope::{is_stringlike, Value};
use super::syntax::{self, Annotation, Class};
use super::{Call, Ctx, Place, Reader};
use argus_core::fact;
use tree_sitter::Node;

const KAFKA: &[&str] = &["org.springframework.kafka.annotation"];
const RABBIT: &[&str] = &["org.springframework.amqp.rabbit.annotation"];
const JMS: &[&str] = &["org.springframework.jms.annotation"];
const SQS: &[&str] = &[
    "io.awspring.cloud.sqs.annotation",
    "io.awspring.cloud.messaging.listener.annotation",
    "org.springframework.cloud.aws.messaging.listener.annotation",
];
const PRODUCER: &str = "org.apache.kafka.clients.producer";
const CONSUMER: &str = "org.apache.kafka.clients.consumer";

/// What sends a message, and where the types of it are.
const TEMPLATES: &[(&str, &[&str], Broker)] = &[
    (
        "org.springframework.kafka.core",
        &["KafkaTemplate", "KafkaOperations"],
        Broker::Kafka,
    ),
    (
        "org.springframework.kafka.core.reactive",
        &["ReactiveKafkaProducerTemplate"],
        Broker::Kafka,
    ),
    (
        "org.springframework.amqp.rabbit.core",
        &["RabbitTemplate", "RabbitOperations", "RabbitMessagingTemplate"],
        Broker::Rabbit,
    ),
    (
        "org.springframework.amqp.core",
        &["AmqpTemplate", "AsyncAmqpTemplate"],
        Broker::Rabbit,
    ),
    (
        "org.springframework.amqp.rabbit",
        &["AsyncRabbitTemplate"],
        Broker::Rabbit,
    ),
    (
        "org.springframework.jms.core",
        &["JmsTemplate", "JmsOperations", "JmsMessagingTemplate"],
        Broker::Queue,
    ),
    (
        "io.awspring.cloud.sqs.operations",
        &["SqsTemplate", "SqsOperations"],
        Broker::Queue,
    ),
    (
        "io.awspring.cloud.messaging.core",
        &["QueueMessagingTemplate"],
        Broker::Queue,
    ),
    (
        "org.springframework.cloud.aws.messaging.core",
        &["QueueMessagingTemplate"],
        Broker::Queue,
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Broker {
    Kafka,
    Rabbit,
    /// The queue is the first argument: JMS, SQS.
    Queue,
}

impl<'a> Reader<'a> {
    /// `@KafkaListener` and the others, on a method or on a class whose methods
    /// share it.
    pub(super) fn listeners(&mut self, class: &Class<'a>, at: &Place<'a>) {
        for a in &class.annotations {
            self.listener(a, at.id, at.frame);
        }
        for m in &class.methods {
            let owner = self.method_id(m, at);
            for a in &m.annotations {
                self.listener(a, owner, at.frame);
            }
        }
    }

    fn listener(&mut self, a: &Annotation<'a>, owner: &'a str, frame: usize) {
        // `@KafkaListeners({@KafkaListener(...), ...})`
        let container = matches!(self.imports.from(a.name, KAFKA), Some("KafkaListeners"))
            || matches!(self.imports.from(a.name, RABBIT), Some("RabbitListeners"));
        if container {
            for inner in a.arg(&["value"]).map_or(Vec::new(), |v| self.inner(v)) {
                if !syntax::last_segment(inner.name).ends_with("Listeners") {
                    self.listener(&inner, owner, frame);
                }
            }
            return;
        }
        let lines = self.src.lines(a.node);
        if self.imports.from(a.name, KAFKA) == Some("KafkaListener") {
            for topic in self.names(a, &["topics"], frame) {
                self.consume(owner, &topic, "topic", lines);
            }
            for partition in a.arg(&["topicPartitions"]).map_or(Vec::new(), |v| self.inner(v)) {
                for topic in self.names(&partition, &["topic"], frame) {
                    self.consume(owner, &topic, "topic", lines);
                }
            }
            // A pattern is not the name of one topic.
            for mut pattern in self.names(a, &["topicPattern"], frame) {
                pattern.certain = false;
                self.consume(owner, &pattern, "topic", lines);
            }
        } else if self.imports.from(a.name, RABBIT) == Some("RabbitListener") {
            for queue in self.names(a, &["queues"], frame) {
                self.consume(owner, &queue, "queue", lines);
            }
            let mut declared = a.arg(&["queuesToDeclare"]).map_or(Vec::new(), |v| self.inner(v));
            for binding in a.arg(&["bindings"]).map_or(Vec::new(), |v| self.inner(v)) {
                declared.extend(binding.arg(&["value"]).map_or(Vec::new(), |v| self.inner(v)));
            }
            for queue in declared {
                let names = self.names(&queue, &["name"], frame);
                let names = if names.is_empty() {
                    self.names(&queue, &["value"], frame)
                } else {
                    names
                };
                for name in names {
                    self.consume(owner, &name, "queue", lines);
                }
            }
        } else if self.imports.from(a.name, JMS) == Some("JmsListener") {
            for queue in self.names(a, &["destination"], frame) {
                self.consume(owner, &queue, "queue", lines);
            }
        } else if self.imports.from(a.name, SQS) == Some("SqsListener") {
            for queue in self.names(a, &["value", "queueNames"], frame) {
                self.consume(owner, &queue, "queue", lines);
            }
        }
    }

    fn inner(&self, value: Node<'a>) -> Vec<Annotation<'a>> {
        syntax::nested_annotations(value, self.text)
    }

    fn names(&self, a: &Annotation<'a>, arg: &[&str], frame: usize) -> Vec<Value> {
        a.values(arg, self.text)
            .into_iter()
            .map(|v| self.annotation_text(v, frame))
            .collect()
    }

    fn consume(&mut self, owner: &str, name: &Value, kind: &str, lines: (i64, i64)) {
        self.queue(owner, fact::QUEUE_CONSUME, name, kind, lines);
    }

    fn queue(&mut self, owner: &str, kind: &str, name: &Value, detail: &str, lines: (i64, i64)) {
        let key = name.key();
        // SQS takes the address of a queue too; its name is the last part.
        let key = match key.contains("://") {
            true => key.rsplit('/').next().unwrap_or(&key),
            false => key.trim(),
        };
        if !key.is_empty() {
            self.fact((owner, lines), kind, key, detail, name.literal(), "");
        }
    }

    /// `kafkaTemplate.send("orders", ...)`, `rabbitTemplate.convertAndSend("exchange", "key", ...)`
    pub(super) fn queue_call(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        if link.name == "ProducerRecord" && call.is_bare() {
            // Kotlin's constructor call.
            return self.producer_record(link.name, link.arg(0, &["topic"]), link.lines, ctx);
        }
        if link.name == "subscribe" && self.imports.uses(CONSUMER) {
            return self.subscribe(call, ctx);
        }
        if !matches!(
            link.name,
            "send" | "convertAndSend" | "convertSendAndReceive" | "sendAndReceive" | "sendAsync"
        ) {
            return;
        }
        let Some((broker, sure)) = self.broker(call, ctx) else {
            return;
        };
        let text = |at: usize| {
            let arg = link.arg(at, &[]).filter(|a| is_stringlike(*a))?;
            Some(self.scope.eval(arg, ctx.frame))
        };
        let count = link.args.len() + usize::from(link.lambda.is_some());
        let Some(mut first) = text(0).filter(|_| count > 1) else {
            return;
        };
        first.certain &= sure;
        match broker {
            Broker::Kafka => self.queue(ctx.owner, fact::QUEUE_PUBLISH, &first, "topic", link.lines),
            Broker::Queue => self.queue(ctx.owner, fact::QUEUE_PUBLISH, &first, "queue", link.lines),
            Broker::Rabbit => {
                // (key, message) goes to the queue with the name of the key;
                // (exchange, key, message) to an exchange. With three arguments
                // the last one can also be what changes the message.
                let second = text(1);
                let last_is_block = link.block().is_some();
                let by_key = count == 2 || (count == 3 && last_is_block);
                if by_key {
                    return self.queue(ctx.owner, fact::QUEUE_PUBLISH, &first, "queue", link.lines);
                }
                let second_is_key = count > 3 || second.as_ref().is_some_and(Value::has_text);
                first.certain &= second_is_key;
                let default_exchange = first.plain().is_some_and(|e| e.is_empty());
                match second {
                    Some(key) if default_exchange => {
                        self.queue(ctx.owner, fact::QUEUE_PUBLISH, &key, "queue", link.lines);
                    }
                    _ => self.queue(ctx.owner, fact::QUEUE_PUBLISH, &first, "exchange", link.lines),
                }
            }
        }
    }

    /// What a message is sent with, and whether its type is written here. A
    /// field of a class above this one is known by its name only.
    fn broker(&self, call: &Call<'a, '_>, ctx: &Ctx<'a>) -> Option<(Broker, bool)> {
        if let Some(ty) = self.receiver_type(call, ctx) {
            return TEMPLATES
                .iter()
                .find(|(package, names, _)| self.imports.from(&ty, &[*package]).is_some_and(|n| names.contains(&n)))
                .map(|(_, _, broker)| (*broker, true));
        }
        let name = call.before()?.name.to_lowercase();
        let by_name = [
            ("kafkatemplate", "org.springframework.kafka", Broker::Kafka),
            ("rabbittemplate", "org.springframework.amqp", Broker::Rabbit),
            ("jmstemplate", "org.springframework.jms", Broker::Queue),
        ];
        by_name
            .iter()
            .find(|(n, package, _)| name.ends_with(n) && self.imports.uses(package))
            .map(|(_, _, broker)| (*broker, false))
    }

    /// `new ProducerRecord<>("orders", key, order)` of Kafka's own client.
    pub(super) fn producer_record(&mut self, ty: &str, topic: Option<Node<'a>>, lines: (i64, i64), ctx: &Ctx<'a>) {
        if self.imports.from(ty, &[PRODUCER]) != Some("ProducerRecord") {
            return;
        }
        if let Some(topic) = topic.filter(|t| is_stringlike(*t)) {
            let topic = self.scope.eval(topic, ctx.frame);
            self.queue(ctx.owner, fact::QUEUE_PUBLISH, &topic, "topic", lines);
        }
    }

    /// `consumer.subscribe(List.of("orders"))`
    fn subscribe(&mut self, call: &Call<'a, '_>, ctx: &Ctx<'a>) {
        let link = call.link();
        let is_consumer = self
            .receiver_type(call, ctx)
            .and_then(|t| self.imports.from(&t, &[CONSUMER]).map(str::to_string))
            .is_some_and(|t| t.ends_with("Consumer"));
        let Some(topics) = link.arg(0, &["topics"]).filter(|_| is_consumer) else {
            return;
        };
        let list = syntax::chain(topics, self.text);
        let items: Vec<Node<'a>> = match list.links.last() {
            Some(l)
                if matches!(
                    l.name,
                    "of" | "asList" | "singletonList" | "singleton" | "listOf" | "setOf"
                ) =>
            {
                l.args.iter().map(|a| a.value).collect()
            }
            _ => return,
        };
        for item in items {
            let topic = self.scope.eval(item, ctx.frame);
            self.queue(ctx.owner, fact::QUEUE_CONSUME, &topic, "topic", link.lines);
        }
    }
}
