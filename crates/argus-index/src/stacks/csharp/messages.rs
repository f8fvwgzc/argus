//! Messages: MassTransit and NServiceBus by the type of the message, RabbitMQ,
//! Azure Service Bus and Kafka by the name of the queue or topic.

use super::syntax::{parameters, Args, Chain, Link, Type};
use super::walk::Reader;
use argus_core::fact;
use std::collections::HashMap;
use tree_sitter::Node;

/// Types of MassTransit and NServiceBus that send the object they are given.
const SENDERS: &[&str] = &[
    "IPublishEndpoint",
    "ISendEndpoint",
    "IBus",
    "IBusControl",
    "ConsumeContext",
    "ITopicProducer",
    "IMessageSession",
    "IEndpointInstance",
    "IMessageHandlerContext",
];

impl<'a> Reader<'_, 'a> {
    /// `class PlacedConsumer : IConsumer<OrderPlaced>`.
    pub(super) fn consumer_class(&mut self, index: usize) {
        let src = self.src;
        let class = &self.names.classes[index];
        let mut found = Vec::new();
        // The methods by the types in their first parameter. Of several with the
        // same name the first one that takes a message has it.
        let mut takes: HashMap<(&str, &str), Node<'a>> = HashMap::new();
        let consumes = class
            .bases
            .iter()
            .any(|b| matches!(b.name, "IConsumer" | "IHandleMessages"));
        for method in class.methods().filter(|_| consumes) {
            let name = method.child_by_field_name("name").map_or("", |n| src.text(n));
            let first = method.child_by_field_name("parameters").map(|p| parameters(src, p));
            let first = first.and_then(|p| p.first().copied()).and_then(|(_, ty)| ty);
            for ty in first.map_or_else(Vec::new, |ty| types_in(src, ty)) {
                takes.entry((name, ty)).or_insert(method);
            }
        }
        for base in &class.bases {
            // Kafka's `IConsumer<TKey, TValue>` is something else.
            let method = match (base.name, base.args.len()) {
                ("IConsumer", 1) => "Consume",
                ("IHandleMessages", 1) => "Handle",
                _ => continue,
            };
            let mut message = Type::of(src, base.args[0]);
            if message.name == "Batch" && message.args.len() == 1 {
                message = Type::of(src, message.args[0]);
            }
            if message.name.is_empty() || self.names.type_parameters.contains(message.name) || class.is_interface() {
                continue;
            }
            let handler = takes.get(&(method, message.name));
            let symbol = handler.and_then(|m| self.names.symbol(src, *m));
            let owner = symbol.map_or(self.frame().symbol, |s| s.id.as_str());
            let node = handler.filter(|_| symbol.is_some()).map_or(class.node, |m| *m);
            found.push((owner, message.name, node));
        }
        for (owner, message, node) in found {
            let lines = src.lines(node).0;
            let site = crate::facts::fact_site(
                src.path,
                owner,
                fact::QUEUE_CONSUME,
                message,
                "message",
                (lines, lines),
                true,
            );
            self.found.facts.push(site);
        }
    }

    pub(super) fn message_chain(&mut self, chain: &Chain<'a>) {
        for (i, link) in chain.links.iter().enumerate() {
            let Some(args) = &link.args else { continue };
            match link.name {
                "Publish" | "Send" | "Produce" | "ProduceAsync" | "Subscribe" => {
                    self.sent_or_subscribed(chain, i, args);
                }
                "ReceiveEndpoint" => self.queue(fact::QUEUE_CONSUME, args.get("queueName", 0), "queue", link),
                "GetSendEndpoint" => self.send_endpoint(args, link),
                "BasicPublish" | "BasicPublishAsync" => self.basic_publish(args, link),
                "BasicConsume" | "BasicConsumeAsync" | "BasicGet" | "BasicGetAsync" => {
                    let queue = args.get("queue", 0).map(|q| self.declared_queue(q));
                    self.queue(fact::QUEUE_CONSUME, queue, "queue", link);
                }
                "CreateSender" | "CreateReceiver" | "CreateProcessor" | "CreateSessionProcessor" => {
                    self.service_bus(chain, i, args);
                }
                _ => {}
            }
        }
    }

    /// A fact for a queue whose name is written.
    fn queue(&mut self, kind: &str, name: Option<Node<'a>>, detail: &str, link: &Link<'a>) {
        let Some((name, certain)) = name.and_then(|n| self.written(n)) else {
            return;
        };
        if !name.is_empty() {
            self.fact(kind, &name, detail, link.node, certain);
        }
    }

    fn sent_or_subscribed(&mut self, chain: &Chain<'a>, at: usize, args: &Args<'a>) {
        let src = self.src;
        let link = &chain.links[at];
        let receiver = self.receiver(chain, at);
        let ty = receiver.ty.name;
        let maybe_kafka = ty.is_empty() && !receiver.is_call && self.words.kafka;
        match link.name {
            "Produce" | "ProduceAsync" if ty == "IProducer" || maybe_kafka => {
                self.queue(fact::QUEUE_PUBLISH, args.get("topic", 0), "topic", link);
            }
            "Subscribe" if (ty == "IConsumer" && receiver.ty.args.len() == 2) || maybe_kafka => {
                let topics = args.get("topics", 0).or_else(|| args.named("topic"));
                for topic in topics.map_or_else(Vec::new, |t| self.names_in(t)) {
                    self.fact(fact::QUEUE_CONSUME, &topic, "topic", link.node, true);
                }
            }
            "Subscribe" => {}
            _ if SENDERS.contains(&ty) => {
                let written = link.types.first().map(|t| Type::of(src, *t).name);
                let of_producer = (ty == "ITopicProducer").then(|| receiver.ty.arg(src, 0));
                let message = written
                    .or(of_producer)
                    .or_else(|| Some(self.type_of(args.get("message", 0)?).name));
                let message = message.filter(|m| !m.is_empty() && !self.names.type_parameters.contains(m));
                if let Some(message) = message.filter(|m| *m != "object") {
                    self.fact(fact::QUEUE_PUBLISH, message, "message", link.node, true);
                }
            }
            _ => {}
        }
    }

    /// `GetSendEndpoint(new Uri("queue:orders"))`.
    fn send_endpoint(&mut self, args: &Args<'a>, link: &Link<'a>) {
        let Some((address, certain)) = args.get("address", 0).and_then(|a| self.url_of(a)) else {
            return;
        };
        for (scheme, detail) in [("queue:", "queue"), ("exchange:", "exchange"), ("topic:", "topic")] {
            if let Some(name) = address.strip_prefix(scheme).filter(|n| !n.is_empty()) {
                self.fact(fact::QUEUE_PUBLISH, name, detail, link.node, certain);
            }
        }
    }

    /// On the exchange without a name the routing key is the name of the queue.
    fn basic_publish(&mut self, args: &Args<'a>, link: &Link<'a>) {
        let exchange = args.get("exchange", 0).map(|e| self.text_of(e));
        let Some(exchange) = exchange.filter(|e| e.is_text) else {
            return;
        };
        if exchange.whole().as_deref() == Some("") {
            let queue = args.get("routingKey", 1).map(|q| self.declared_queue(q));
            self.queue(fact::QUEUE_PUBLISH, queue, "queue", link);
        } else {
            self.fact(
                fact::QUEUE_PUBLISH,
                &exchange.key(),
                "exchange",
                link.node,
                exchange.certain,
            );
        }
    }

    /// `queue.QueueName`, after `var queue = channel.QueueDeclare("orders", ...)`,
    /// stands for that name.
    fn declared_queue(&self, name: Node<'a>) -> Node<'a> {
        let chain = Chain::of(self.src, name);
        let of_queue = chain.links.last().is_some_and(|l| l.name == "QueueName");
        let variable = self.start(&chain).0.filter(|_| of_queue);
        let declared = variable.and_then(|v| self.variable(v)?.queue);
        declared.unwrap_or(name)
    }

    /// The name in `channel.QueueDeclare("orders", ...)`.
    pub(super) fn queue_in(&self, value: Node<'a>) -> Option<Node<'a>> {
        let chain = Chain::of(self.src, value);
        let mut declares = chain.links.iter().filter(|l| l.name.starts_with("QueueDeclare"));
        declares.next()?.arg("queue", 0)
    }

    fn service_bus(&mut self, chain: &Chain<'a>, at: usize, args: &Args<'a>) {
        let link = &chain.links[at];
        let receiver = self.receiver(chain, at);
        let by_text = receiver.ty.name.is_empty() && self.words.service_bus;
        if receiver.ty.name != "ServiceBusClient" && !by_text {
            return;
        }
        if link.name == "CreateSender" {
            // It does not say whether this is a queue or a topic.
            return self.queue(fact::QUEUE_PUBLISH, args.get("queueOrTopicName", 0), "queue", link);
        }
        let subscription = args.get("subscriptionName", 1);
        let topic = args.named("topicName").is_some()
            || subscription.is_some_and(|s| !s.kind().ends_with("object_creation_expression"));
        let name = args.named("topicName").or_else(|| args.get("queueName", 0));
        self.queue(fact::QUEUE_CONSUME, name, if topic { "topic" } else { "queue" }, link);
    }
}

/// The name of a type and those of the types in it, the first of each: `Batch`
/// and `Order` for `ConsumeContext<Batch<Order>>`.
fn types_in<'a>(src: &crate::stacks::Source<'a>, ty: Node<'a>) -> Vec<&'a str> {
    let mut found = Vec::new();
    let mut next = Some(ty);
    while let Some(ty) = next.filter(|_| found.len() < 4) {
        let ty = Type::of(src, ty);
        found.push(ty.name);
        next = ty.args.first().copied();
    }
    found
}
