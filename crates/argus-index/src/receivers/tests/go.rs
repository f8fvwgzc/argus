use super::{facts, parse, typed as typed_in};
use argus_core::fact;

const FILE: &str = "shop/orders.go";

fn typed(src: &str) -> Vec<String> {
    typed_in(FILE, src)
}

#[test]
fn parameters_receivers_and_fields_have_the_type_that_is_written() {
    let src = r#"package shop

import (
	"net/http"
	"log"

	"example.com/shop/mail"
	data "example.com/shop/internal/store/v2"
)

type Service struct {
	store  *data.Orders
	sender mail.Sender
	client *http.Client
	logger log.Logger
	items  []Order
	count  int
	*Base
	mail.Queue
}

func (s *Service) Close(order *Order, w http.ResponseWriter, box mail.Box[Order]) {
	s.Check()
	s.store.Save(order)
	order.Close()
	w.Write(nil)
	box.Put(order)
}
"#;
    assert_eq!(
        facts(FILE, src, fact::TYPED),
        [
            "Service.Close 24: s = Service",
            "Service.Close 25: order = Order",
            "Service.Close 26: w = http.ResponseWriter",
            "Service.Close 27: box = mail.Box",
        ]
    );
    assert_eq!(
        facts(FILE, src, fact::FIELD),
        [
            "Service 12: store = data.Orders",
            "Service 13: sender = mail.Sender",
            "Service 14: client = http.Client",
            "Service 15: logger = log.Logger",
            "Service 18: Base = Base",
            "Service 19: Queue = mail.Queue",
        ]
    );
}

#[test]
fn a_variable_has_the_type_of_what_it_is_given() {
    let src = r#"package shop

import "example.com/shop/store"

var shared = store.Open("x")

func run(s *Service) {
	var a Order
	b := Order{Id: 1}
	c := &Order{}
	d := new(Order)
	e, err := NewOrder(1)
	f := store.Open("y")
	g := s.next()
	h := c
	i := *c
	j, ok := store.Find(1).(*Order)
	var k store.Reader = c
	l := NewList[Order]()
	m := s.store.Find(1)
	a.Go()
	b.Go()
	c.Go()
	d.Go()
	e.Go()
	f.Go()
	g.Go()
	h.Go()
	i.Go()
	j.Go()
	k.Go()
	l.Go()
	m.Go()
	err.Error()
	shared.Go()
}
"#;
    assert_eq!(
        typed(src),
        [
            // `s.next()` is a call on the whole name.
            "14: s = Service",
            "20: s = Service",
            "21: a = Order",
            "22: b = Order",
            "23: c = Order",
            "24: d = Order",
            "25: e = NewOrder()",
            "26: f = store.Open()",
            "27: g = Service.next()",
            "28: h = Order",
            "29: i = Order",
            "30: j = Order",
            "31: k = store.Reader",
            "32: l = NewList()",
            "35: shared = store.Open()",
        ]
    );
}

#[test]
fn a_field_of_a_struct_of_the_file_is_followed() {
    let src = r#"package shop

type Service struct{ store *Store }

func (s *Service) run(other Other) {
	found := s.store.Find(1)
	found.Close()
	unknown := other.store.Find(1)
	unknown.Close()
	store := s.store
	store.Close()
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: s = Service",
            "7: found = Store.Find()",
            "8: other = Other",
            "11: store = Store",
        ]
    );
}

#[test]
fn a_loop_gives_what_the_list_holds() {
    let src = r#"package shop

func run(orders []*Order, byName map[string]Cart, jobs <-chan Job, done chan Job, lines ...Line) {
	for i, order := range orders {
		order.Close(i)
	}
	for order := range orders {
		order.Close()
	}
	for _, cart := range byName {
		cart.Close()
	}
	for job := range jobs {
		job.Run()
	}
	for _, line := range lines {
		line.Close()
	}
	for _, order := range append(orders, nil) {
		order.Close()
	}
	first := orders[0]
	first.Close()
	orders[0].Close()
	job := <-done
	job.Run()
	select {
	case next := <-done:
		next.Run()
	}
}
"#;
    assert_eq!(
        typed(src),
        [
            "5: order = Order",
            "11: cart = Cart",
            "14: job = Job",
            "17: line = Line",
            "20: order = Order",
            "23: first = Order",
            "26: job = Job",
            "29: next = Job",
        ]
    );
}

#[test]
fn a_type_switch_gives_one_name_the_type_of_each_case() {
    let src = r#"package shop

func run(shape Shape) {
	switch s := shape.(type) {
	case *Circle:
		s.Draw()
	case Square, *Box:
		s.Draw()
	case nil:
		s.Draw()
	default:
		s.Draw()
	}
	if c, ok := shape.(*Circle); ok {
		c.Draw()
	}
	shape.Draw()
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: s = Circle",
            "8: s = Shape",
            "10: s = Shape",
            "12: s = Shape",
            "15: c = Circle",
            "17: shape = Shape",
        ]
    );
}

#[test]
fn the_nearest_declaration_counts() {
    let src = r#"package shop

import "example.com/shop/store"

func run(a *Order) {
	a.Go()
	if a := find(); a != nil {
		a.Go()
	}
	{
		a := something.Value
		a.Go()
	}
	each(func(a Cart) { a.Go() })
	a, err := NewCart()
	a.Go()
	store.Open()
	func() {
		store := Orders{}
		store.Open()
	}()
	var plain string
	plain.Go()
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: a = Order",
            "8: a = find()",
            "14: a = Cart",
            // `:=` gives the parameter another value and no other type.
            "16: a = Order",
            "20: store = Orders",
        ]
    );
}

#[test]
fn a_type_parameter_is_no_type_of_that_name() {
    let src = r#"package shop

type Stack[Order any] struct{ top Order }

func Each[Order any, S Shape](order Order, shape S) Order {
	order.Close()
	shape.Draw()
	return order
}

func plain(order Order) { order.Close() }
"#;
    assert_eq!(typed(src), ["7: shape = Shape", "11: order = Order"]);
    assert_eq!(facts(FILE, src, fact::FIELD), Vec::<String>::new());
    assert_eq!(facts(FILE, src, fact::RETURNS), Vec::<String>::new());
}

#[test]
fn functions_return_the_first_of_their_results() {
    let src = r#"package shop

import "example.com/shop/store"

func NewOrder() *Order { return nil }
func Find(id int) (*store.Order, error) { return nil, nil }
func Look(id int) (order Order, ok bool) { return }
func Pair() (Order, Cart) { return }
func Count() (int, error) { return 0, nil }
func All() ([]Order, error) { return nil, nil }
func Fail() error { return nil }
func (s *Service) Store() store.Store { return s.store }
func Nothing() {}
"#;
    assert_eq!(
        facts(FILE, src, fact::RETURNS),
        [
            "NewOrder 5: Order = ",
            "Find 6: store.Order = error",
            "Look 7: Order = ",
            "Pair 8: Order = ",
            "Service.Store 12: store.Store = ",
        ]
    );
}

#[test]
fn a_package_has_the_name_that_the_file_gives_it() {
    let src = r#"package shop

import (
	"log"
	weblog "example.com/shop/log"
	"example.com/shop/v2"
	"example.com/yaml.v3"
)

func run(a *log.Logger, b *weblog.Logger) {
	a.Print()
	b.Print()
	c := shop.Open()
	c.Close()
	d := yaml.Open()
	d.Close()
	// A variable of another file.
	e := other.Open()
	e.Close()
	log := weblog.New()
	f := log.With(1)
	f.Print()
}
"#;
    assert_eq!(
        typed(src),
        [
            "11: a = log.Logger",
            "12: b = weblog.Logger",
            "14: c = shop.Open()",
            "16: d = yaml.Open()",
            // `log.With(1)` is asked of the variable, whose type is a result.
            "21: log = weblog.New()",
        ]
    );
}

#[test]
fn types_of_a_function_stay_in_it() {
    let src = "package shop\n\nfunc a() { x := Cart{}; x.Close() }\n\nfunc b() { x.Close(); y := make(chan int); y.Close() }\n";
    assert_eq!(typed(src), ["3: x = Cart"]);
    assert!(parse(FILE, src).calls.iter().any(|c| c.receiver == "x" && c.line == 5));
}
