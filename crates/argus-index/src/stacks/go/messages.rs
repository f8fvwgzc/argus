//! What goes out of a service: HTTP calls and queues; and where each call of a
//! file is sent to the reader that knows it.

use super::imports::{Import, Library};
use super::syntax::{children, field, unwrap};
use super::texts::Key;
use super::types::{Home, Type};
use super::walk::{Call, Reader, Value};
use crate::facts::{fact_about, fact_site, url_shape, UrlShape};
use argus_core::fact;
use std::rc::Rc;
use tree_sitter::Node;

fn title_method(name: &str) -> Option<&'static str> {
    Some(match name {
        "Get" => "GET",
        "Post" | "PostForm" => "POST",
        "Put" => "PUT",
        "Patch" => "PATCH",
        "Delete" => "DELETE",
        "Head" => "HEAD",
        "Options" => "OPTIONS",
        _ => return None,
    })
}

impl<'a> Reader<'a> {
    /// A function of an imported package.
    pub fn package_call(&mut self, call: &Call<'a>, import: Import<'a>) -> Value<'a> {
        let library = import.library;
        if let Some(value) = self.router_package_call(call, import) {
            return value;
        }
        if let Some(value) = self.graph_call(call) {
            return value;
        }
        if let Some(value) = self.data_package_call(call, import) {
            return value;
        }
        match (library, call.method) {
            (Library::Http, "Get" | "Head" | "Post" | "PostForm") => {
                let method = title_method(call.method).unwrap_or("ANY");
                self.http_call(call, method, 0, None, true);
                return Value::Unknown;
            }
            (Library::Http, "NewRequest" | "NewRequestWithContext") => {
                let at = usize::from(call.method.ends_with("Context"));
                let method = call.values.get(at).and_then(|v| self.plain(v));
                let method = method.unwrap_or_else(|| "ANY".to_string()).to_ascii_uppercase();
                // An empty method is GET.
                let method = if method.is_empty() { "GET".to_string() } else { method };
                self.http_call(call, &method, at + 1, None, true);
                return Value::Unknown;
            }
            (Library::Fmt, "Sprintf") => return self.formatted(call),
            (Library::Fmt, "Fprintf") => {
                let rest = Call {
                    node: call.node,
                    method: call.method,
                    lines: call.lines,
                    receiver: None,
                    receiver_node: None,
                    args: call.args.iter().skip(1).copied().collect(),
                    values: call.values.iter().skip(1).cloned().collect(),
                };
                if let Some(builder) = call.args.first().map(|a| self.variable(*a)) {
                    if matches!(call.values.first(), Some(Value::Text(_))) {
                        let text = self.formatted(&rest);
                        self.append_to(builder, &text, call.node);
                    }
                }
                return Value::Unknown;
            }
            (Library::Strings, "TrimSpace") => {
                return call.values.first().cloned().unwrap_or(Value::Unknown);
            }
            (Library::Resty, "New" | "NewWithClient" | "R") => {
                self.clients.push(Some(Key {
                    text: String::new(),
                    literal: true,
                }));
                return Value::Client(self.clients.len() - 1);
            }
            _ => {}
        }
        if let Some(of) = made_by(library, call.method) {
            return Value::Instance(library_type(library, of));
        }
        let name = self.callee(call);
        match library {
            Library::Other => self.wrapped(&name, None, call.values.clone(), false),
            // `http.HandlerFunc(f)`, `gin.WrapF(f)`: the package itself handles nothing.
            _ => {
                let value = self.wrapped("", None, call.values.clone(), true);
                match value {
                    Value::Made(made) if made.router.is_none() => Value::Unknown,
                    other => other,
                }
            }
        }
    }

    /// The name of the variable in `&b`.
    fn variable(&self, node: Node<'a>) -> &'a str {
        let node = unwrap(node);
        self.text(field(node, "operand").unwrap_or(node))
    }

    /// A method call.
    pub fn method_call(&mut self, call: &Call<'a>) -> Value<'a> {
        match &call.receiver {
            Some(Value::Router(router)) => return self.router_call(call, *router, true),
            Some(Value::Route(route)) => return self.route_call(call, *route),
            Some(Value::Query(query)) => return self.query_call(call, query.clone()),
            Some(Value::Builder(builder)) => return self.builder_call(call, *builder),
            Some(Value::Client(client)) => return self.client_call(call, *client),
            // A strings.Builder is the text that was written into it.
            Some(text @ Value::Text(_)) => match call.method {
                "WriteString" => {
                    if let (Some(to), Some((more, node))) = (call.receiver_node, call.arg(0)) {
                        self.append_to(self.text(to), more, node);
                    }
                    return Value::Unknown;
                }
                "String" => return text.clone(),
                _ => return Value::Unknown,
            },
            _ => {}
        }
        if let Some(value) = self.graph_call(call) {
            return value;
        }
        if let Some(value) = self.sql_call(call) {
            return value;
        }
        let of = match &call.receiver {
            Some(Value::Instance(of)) => Some(*of),
            _ => None,
        };
        if let Some(of) = of.filter(|of| !of.list) {
            if of.home == Home::Here {
                if let Some(function) = self.methods.get(&(of.name, call.method)).copied() {
                    return self.call_of_this_file(call, &function);
                }
            }
            if of.is(Library::Http, "Client") {
                if let Some(method) = title_method(call.method) {
                    self.http_call(call, method, 0, None, true);
                }
                return Value::Unknown;
            }
            if of.is(Library::Squirrel, "StatementBuilderType") {
                return self.builder_call(call, super::data::Builder::squirrel());
            }
            if of.home == Home::Package(Library::Bun) {
                return self.bun_call(call).unwrap_or(Value::Unknown);
            }
        }
        if let Some(value) = self.queue_call(call, of) {
            return value;
        }
        // A type of another library is no router and no database.
        let is_foreign = of.is_some_and(|of| !matches!(of.home, Home::Here | Home::Package(Library::Other)))
            || of.is_some_and(|of| of.home == Home::Here && self.types.struct_fields(of.name).is_some());
        if !is_foreign {
            if let Some(value) = self.unknown_data_call(call) {
                return value;
            }
            if let Some(value) = self.unknown_router_call(call) {
                return value;
            }
        }
        let name = self.callee(call);
        self.wrapped(&name, None, call.values.clone(), false)
    }

    // -----------------------------------------------------------------------
    // HTTP calls
    // -----------------------------------------------------------------------

    /// A request to the URL at `at`. `base` is the one its client puts in front.
    fn http_call(&mut self, call: &Call<'a>, method: &str, at: usize, base: Option<&Key>, certain: bool) {
        let Some((url, node)) = call.arg(at) else { return };
        if !matches!(url, Value::Text(_)) {
            return;
        }
        for mut key in self.keys(url, node) {
            let Some(shape) = url_shape(&key.text) else { continue };
            if let (Some(base), UrlShape::Path) = (base, shape) {
                key = Key {
                    text: format!(
                        "{}/{}",
                        base.text.trim_end_matches('/'),
                        key.text.trim_start_matches('/')
                    ),
                    literal: key.literal && base.literal,
                };
            }
            let site = fact_site(
                self.path,
                &self.owner().id,
                fact::API_CALL,
                &key.text,
                method,
                call.lines,
                key.literal && certain,
            );
            self.facts.push(site);
        }
    }

    /// A method of a resty client, or of a request made from it.
    fn client_call(&mut self, call: &Call<'a>, client: usize) -> Value<'a> {
        let same = Value::Client(client);
        match call.method {
            "SetBaseURL" | "SetHostURL" => {
                self.clients[client] = call.arg(0).map(|(url, node)| self.key(url, node));
                same
            }
            "Execute" => {
                let method = call.values.first().and_then(|v| self.plain(v));
                let base = self.clients[client].clone();
                let method = method.unwrap_or_else(|| "ANY".to_string());
                self.http_call(
                    call,
                    &method,
                    1,
                    base.as_ref().filter(|b| !b.text.is_empty()),
                    base.is_some(),
                );
                Value::Unknown
            }
            method => match title_method(method) {
                Some(method) => {
                    let base = self.clients[client].clone();
                    // A client from elsewhere may put a base in front.
                    self.http_call(
                        call,
                        method,
                        0,
                        base.as_ref().filter(|b| !b.text.is_empty()),
                        base.is_some(),
                    );
                    Value::Unknown
                }
                None => same,
            },
        }
    }

    // -----------------------------------------------------------------------
    // Queues
    // -----------------------------------------------------------------------

    fn queue_fact(
        &mut self,
        publish: bool,
        key: &Key,
        detail: &str,
        lines: (i64, i64),
        certain: bool,
        handler: &Value<'a>,
    ) {
        if key.text.is_empty() {
            return;
        }
        let kind = if publish {
            fact::QUEUE_PUBLISH
        } else {
            fact::QUEUE_CONSUME
        };
        let handler = self.handler(handler);
        let owner = handler.symbol().unwrap_or(self.owner());
        let site = fact_site(
            self.path,
            &owner.id,
            kind,
            &key.text,
            detail,
            lines,
            key.literal && certain,
        );
        self.facts.push(fact_about(handler.target(), site));
    }

    /// Publishing and consuming with sarama, NATS and RabbitMQ.
    fn queue_call(&mut self, call: &Call<'a>, of: Option<Type<'a>>) -> Option<Value<'a>> {
        let from = |library: Library| of.is_some_and(|of| of.home == Home::Package(library));
        let none = Value::Unknown;
        let is_text = |v: &&(&Value<'a>, Node<'a>)| matches!(v.0, Value::Text(_));
        let each: Vec<(&Value<'a>, Node<'a>)> = call.each().collect();
        let opaque = of.is_none_or(|of| matches!(of.home, Home::Here | Home::Package(Library::Other)));
        if self.has(Library::Nats) && (from(Library::Nats) || opaque) {
            let publish = match call.method {
                "Publish" | "PublishAsync" | "PublishRequest" | "Request" | "RequestWithContext" => Some(true),
                "Subscribe" | "SubscribeSync" | "QueueSubscribe" | "QueueSubscribeSync" | "ChanSubscribe"
                | "ChanQueueSubscribe" | "PullSubscribe" => Some(false),
                _ => None,
            };
            // The subject is the first one, or behind a context.
            let subject = each.iter().take(2).find(is_text);
            if let (Some(publish), Some((subject, node))) = (publish, subject) {
                let key = self.key(subject, *node);
                let handler = call.values.iter().rev().find(|v| !publish && v.may_handle());
                let handler = handler.unwrap_or(&none).clone();
                self.queue_fact(publish, &key, "topic", call.lines, from(Library::Nats), &handler);
                return Some(Value::Unknown);
            }
            if call.method == "JetStream" {
                let context = library_type(Library::Nats, "JetStreamContext");
                return Some(Value::Instance(context));
            }
        }
        if self.has(Library::Amqp) && (from(Library::Amqp) || opaque) {
            if let Some(value) = self.amqp_call(call, from(Library::Amqp)) {
                return Some(value);
            }
        }
        if self.has(Library::Sarama) && (from(Library::Sarama) || opaque) {
            match (call.method, call.values.as_slice()) {
                ("ConsumePartition", [topic @ Value::Text(_), _, _]) => {
                    let key = self.key(topic, call.args[0]);
                    self.queue_fact(false, &key, "topic", call.lines, from(Library::Sarama), &none);
                    return Some(Value::Unknown);
                }
                ("Consume", [_, Value::Texts(topics), _]) => {
                    self.topics(false, &topics.clone(), call.lines, from(Library::Sarama));
                    return Some(Value::Unknown);
                }
                _ => {}
            }
        }
        None
    }

    /// Each string of a list is the name of a topic.
    fn topics(&mut self, publish: bool, ids: &[usize], lines: (i64, i64), certain: bool) {
        for id in ids {
            if let Some(text) = crate::facts::plain_text(&self.texts[*id].pieces) {
                let key = Key { text, literal: true };
                self.queue_fact(publish, &key, "topic", lines, certain, &Value::Unknown);
            }
        }
    }

    /// `ch.Publish(exchange, key, ...)`, `ch.Consume(queue, ...)`. On the
    /// exchange without a name the key is the name of the queue.
    fn amqp_call(&mut self, call: &Call<'a>, known: bool) -> Option<Value<'a>> {
        let with_context = call.method.contains("WithContext") || call.method.contains("Context");
        let at = usize::from(with_context);
        let count = call.args.len() - at.min(call.args.len());
        match call.method {
            "Channel" if known && call.args.is_empty() => {
                let channel = library_type(Library::Amqp, "Channel");
                Some(Value::Instance(channel))
            }
            "QueueDeclare" | "QueueDeclarePassive" => {
                let (Value::Text(name), _) = call.arg(0)? else {
                    return None;
                };
                Some(Value::Results(Rc::new(vec![Value::Queue(name.clone())])))
            }
            "Publish"
            | "PublishWithContext"
            | "PublishWithDeferredConfirm"
            | "PublishWithDeferredConfirmWithContext"
                if count == 5 =>
            {
                let (exchange, node) = call.arg(at)?;
                if !matches!(exchange, Value::Text(_)) {
                    return Some(Value::Unknown);
                }
                let exchange = self.key(exchange, node);
                if !exchange.text.is_empty() {
                    self.queue_fact(true, &exchange, "exchange", call.lines, known, &Value::Unknown);
                } else if let Some((name @ Value::Text(_), node)) = call.arg(at + 1) {
                    let name = self.key(name, node);
                    self.queue_fact(true, &name, "queue", call.lines, known, &Value::Unknown);
                }
                Some(Value::Unknown)
            }
            "Consume" | "ConsumeWithContext" if count == 7 => {
                if let Some((name @ Value::Text(_), node)) = call.arg(at) {
                    let name = self.key(name, node);
                    self.queue_fact(false, &name, "queue", call.lines, known, &Value::Unknown);
                }
                Some(Value::Unknown)
            }
            _ => None,
        }
    }

    // -----------------------------------------------------------------------
    // Literals of types
    // -----------------------------------------------------------------------

    /// `T{...}`: a list of strings, the settings of a Kafka writer or reader, or
    /// a value of a type.
    pub fn composite(&mut self, node: Node<'a>) -> Value<'a> {
        let of = field(node, "type").and_then(|t| self.types.of(t));
        let elements = field(node, "body").map(children).unwrap_or_default();
        let mut named: Vec<(&'a str, Node<'a>)> = Vec::new();
        let mut plain: Vec<Node<'a>> = Vec::new();
        for element in elements {
            if element.kind() != "keyed_element" {
                plain.push(unwrap(element));
            } else if let (Some(key), Some(value)) = (field(element, "key"), field(element, "value")) {
                named.push((self.text(unwrap(key)), unwrap(value)));
            }
        }
        let Some(of) = of else { return Value::Unknown };
        let is_server = of.home == Home::Package(Library::Http);
        for node in named.iter().map(|(_, n)| *n).chain(plain.iter().copied()) {
            // A router in a field of a struct can be mounted by others.
            if let Some(router) = self.peek(node).and_then(Value::router).filter(|_| !is_server) {
                self.routers[router].escapes = true;
            }
        }
        let is_texts = of.list && of.home == Home::Language && of.name == "string";
        if is_texts || of.is(Library::Pgx, "Identifier") {
            let mut ids = Vec::new();
            for node in named.iter().map(|(_, n)| *n).chain(plain) {
                if let Some(Value::Text(text)) = self.peek(node) {
                    ids.extend(text.ids.iter().copied());
                }
            }
            return Value::Texts(Rc::new(ids));
        }
        self.queue_settings(node, &of, &named);
        self.value_of_type(of)
    }

    /// `kafka.Writer{Topic: "orders"}`, `sarama.ProducerMessage{Topic: "orders"}`, ...
    fn queue_settings(&mut self, node: Node<'a>, of: &Type<'a>, named: &[(&'a str, Node<'a>)]) {
        let (publish, field) = match (of.home, of.name) {
            (Home::Package(Library::Kafka), "Writer" | "WriterConfig" | "Message") => (true, "Topic"),
            (Home::Package(Library::Kafka), "Reader" | "ReaderConfig") => (false, "Topic"),
            (Home::Package(Library::Sarama), "ProducerMessage") => (true, "Topic"),
            (Home::Package(Library::Nats), "Msg") => (true, "Subject"),
            _ => return,
        };
        for (name, value) in named {
            let lines = (self.lines(*value).0, self.lines(*value).1.max(self.lines(node).0));
            match self.peek(*value).cloned() {
                Some(text @ Value::Text(_)) if *name == field => {
                    let key = self.key(&text, *value);
                    self.queue_fact(publish, &key, "topic", lines, true, &Value::Unknown);
                }
                Some(Value::Texts(ids)) if *name == "GroupTopics" => self.topics(publish, &ids, lines, true),
                _ => {}
            }
        }
    }
}

/// The type a function of a library makes, when its methods matter here.
fn made_by(library: Library, function: &str) -> Option<&'static str> {
    Some(match (library, function) {
        (Library::Nats, "Connect") => "Conn",
        (Library::Nats, "New") => "JetStream",
        (Library::Amqp, "Dial" | "DialTLS" | "DialConfig") => "Connection",
        (Library::Sarama, "NewConsumer" | "NewConsumerFromClient") => "Consumer",
        (Library::Sarama, "NewConsumerGroup" | "NewConsumerGroupFromClient") => "ConsumerGroup",
        (Library::Sarama, "NewSyncProducer" | "NewAsyncProducer") => "Producer",
        _ => return None,
    })
}

fn library_type<'a>(library: Library, name: &'static str) -> Type<'a> {
    Type {
        home: Home::Package(library),
        name,
        written: name,
        path: "",
        list: false,
    }
}
