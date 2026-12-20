use super::{facts, parse, typed as typed_in};
use argus_core::fact;

const FILE: &str = "Shop/Orders.cs";

fn typed(src: &str) -> Vec<String> {
    typed_in(FILE, src)
}

#[test]
fn parameters_fields_and_properties_have_the_type_that_is_written() {
    let src = r#"namespace Shop;
public class OrderService
{
    private readonly IOrderStore _store;
    protected Shop.Mail.Sender? Sender { get; set; }
    public void Close(Order order, Cart cart)
    {
        _store.Save(order);
        Sender!.Send(order);
        order.Close();
        cart.Lines.Clear();
        this._store.Save(order);
    }
}
"#;
    assert_eq!(
        facts(FILE, src, fact::TYPED),
        [
            "Shop.OrderService.Close 8: _store = IOrderStore",
            "Shop.OrderService.Close 9: Sender = Shop.Mail.Sender",
            "Shop.OrderService.Close 10: order = Order",
            "Shop.OrderService.Close 11: cart = Cart",
        ]
    );
    assert_eq!(
        facts(FILE, src, fact::FIELD),
        [
            // Asked for by `this._store`.
            "Shop.OrderService 4: _store = IOrderStore",
            "Shop.OrderService 5: Sender = Shop.Mail.Sender",
        ]
    );
}

#[test]
fn a_private_field_is_noted_only_where_something_can_ask_for_it() {
    let src = |partial: &str| {
        format!(
            "{partial}class Basket\n{{\n    private readonly Store _store;\n    Clock clock;\n    const Level Top = Level.High;\n    public event Closed OnClosed;\n    public string Name {{ get; set; }}\n    public List<string> Tags {{ get; set; }}\n    public List<Line> Lines {{ get; set; }}\n    void Add() {{ _store.Add(); }}\n}}\n"
        )
    };
    assert_eq!(facts(FILE, &src(""), fact::FIELD), ["Basket 9: Lines = List"]);
    assert_eq!(
        facts(FILE, &src("partial "), fact::FIELD),
        [
            "Basket 3: _store = Store",
            "Basket 4: clock = Clock",
            "Basket 9: Lines = List"
        ]
    );
}

#[test]
fn a_primary_constructor_is_seen_in_the_whole_class() {
    let src = r#"public class Closer(IOrderStore store, ILogger<Closer> logger) : Base(store)
{
    private readonly int _max = store.Count();
    public Task Close(int id)
    {
        logger.LogInformation("x");
        return store.Close(id);
    }
}
public record Line(Product Product, int Count)
{
    public decimal Price => Product.PriceOf(Count);
}
"#;
    assert_eq!(
        facts(FILE, src, fact::TYPED),
        [
            "Closer 3: store = IOrderStore",
            "Closer.Close 6: logger = ILogger",
            "Closer.Close 7: store = IOrderStore",
            "Line.Price 12: Product = Product",
        ]
    );
    // The parameters of a record are properties, those of a class are not.
    assert_eq!(facts(FILE, src, fact::FIELD), ["Line 10: Product = Product"]);
}

#[test]
fn a_variable_has_the_type_of_what_it_is_given() {
    let src = r#"class A
{
    async Task Run(IOrderStore store, object given)
    {
        Order a = Make();
        var b = new Order();
        Order c = new();
        var d = Make();
        var e = await store.FindAsync(1);
        var f = OrderFactory.Create(1);
        var g = (Order)given;
        var h = given as Order;
        var i = a;
        var j = await store.FindAsync(1).ConfigureAwait(false) ?? throw new Exception();
        var k = Build<Order>().First;
        a.Go();
        b.Go();
        c.Go();
        d.Go();
        e.Go();
        f.Go();
        g.Go();
        h.Go();
        i.Go();
        j.Go();
        k.Go();
    }
}
"#;
    assert_eq!(
        typed(src),
        [
            "9: store = IOrderStore",
            "14: store = IOrderStore",
            "16: a = Order",
            "17: b = Order",
            "18: c = Order",
            "19: d = Make()",
            "20: e = IOrderStore.FindAsync()",
            "21: f = OrderFactory.Create()",
            "22: g = Order",
            "23: h = Order",
            "24: i = Order",
            "25: j = IOrderStore.FindAsync()",
        ]
    );
}

#[test]
fn a_task_nobody_waited_for_is_not_what_it_will_give() {
    let src = r#"class A
{
    Task<Order> Load() => null;
    async Task Run(IOrderStore store)
    {
        var a = store.FindAsync(1);
        var b = Load();
        var c = await Load();
        var d = store.FindAsync(1).Result;
        var e = Load().GetAwaiter().GetResult();
        Task<Order> f = Load();
        var g = await f;
        a.Go();
        b.Go();
        c.Go();
        d.Go();
        e.Go();
        f.Wait();
        g.Go();
    }
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: store = IOrderStore",
            "9: store = IOrderStore",
            "15: c = Load()",
            "16: d = IOrderStore.FindAsync()",
            "17: e = Load()",
            "18: f = Task",
            "19: g = Order",
        ]
    );
}

#[test]
fn a_result_is_followed_by_one_step_and_never_guessed() {
    let src = r#"class A
{
    void Run(Func<Order> make, IServiceProvider services)
    {
        var a = make();
        var b = _store.Find(1);
        var c = new Factory().Make().Copy();
        var d = services.GetRequiredService<IOrderStore>();
        var e = cond ? new Order() : new Cart();
        var f = cond ? new Order() : new Order();
        var g = first ?? new Order();
        a.Go(); b.Go(); c.Go(); d.Go(); e.Go(); f.Go(); g.Go();
    }
}
"#;
    assert_eq!(
        typed(src),
        ["8: services = IServiceProvider", "12: d = IOrderStore", "12: f = Order"]
    );
}

#[test]
fn a_loop_gives_what_the_list_holds() {
    let src = r#"class A
{
    private readonly List<Order> _orders = new();
    async Task Run(IEnumerable<Cart> carts, Line[] lines, Box box, Dictionary<string, Order> byName)
    {
        foreach (var cart in carts) cart.Close();
        foreach (var line in lines) { line.Close(); }
        foreach (var order in _orders.Where(o => o.IsOpen).ToList()) order.Close();
        foreach (Order order in box) order.Close();
        foreach (var thing in box) thing.Close();
        foreach (var (name, order) in byName) order.Close();
        var first = _orders.FirstOrDefault(o => o.Is(1));
        first.Close();
        _orders[0].Close();
        var last = _orders[^1];
        last.Close();
        foreach (var order in from o in _orders where o.Is(1) select o) order.Close();
    }
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: cart = Cart",
            "7: line = Line",
            "8: _orders = List",
            "8: order = Order",
            "9: order = Order",
            "12: _orders = List",
            "13: first = Order",
            "16: last = Order",
            "17: o = Order",
        ]
    );
}

#[test]
fn patterns_bind_a_name_to_the_type_they_ask_for() {
    let src = r#"class A
{
    void Run(Shape shape)
    {
        if (shape is not Circle circle) return;
        circle.Draw();
        shape.Draw();
        while (Next() is Square { Size: > 1 } shape2) shape2.Draw();
        switch (shape)
        {
            case Square s when s.Fits(): s.Draw(); break;
            case Circle s: s.Draw(); break;
            case var s: s.Draw(); break;
        }
        var x = shape switch { Circle c => c.Size(), Square c => c.Size(), _ => 0 };
        if (TryFind(out Order found)) found.Close();
        if (TryFind(out var other)) other.Close();
        try { } catch (ShopException error) { error.Report(); }
        ((Circle)shape).Draw();
    }
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: circle = Circle",
            "7: shape = Shape",
            "8: shape2 = Square",
            "11: s = Square",
            "12: s = Circle",
            // Line 15 calls on two different `c`.
            "16: found = Order",
            "18: error = ShopException",
        ]
    );
}

#[test]
fn the_nearest_declaration_counts() {
    let src = r#"class A
{
    private OrderStore store;
    void Run(List<Cart> carts)
    {
        store.Save();
        carts.ForEach(store => store.Close());
        carts.ForEach((Cart store) => store.Close());
        { var store = Unknown.Value; }
        void Inner(CartStore store) { store.Save(); }
        void Other(string store) { store.Save(); }
    }
    void Own()
    {
        var store = Config.Value;
        store.Save();
    }
    void Once(CartStore store) => store.Save();
    class Inside
    {
        void Run() { store.Save(); shared.Save(); }
    }
    static CartStore shared;
}
"#;
    assert_eq!(
        typed(src),
        [
            "6: store = OrderStore",
            "7: carts = List",
            "8: carts = List",
            "8: store = Cart",
            "10: store = CartStore",
            "18: store = CartStore",
            // An instance has no outer one; the static members are in reach.
            "21: shared = CartStore",
        ]
    );
}

#[test]
fn a_name_with_two_types_has_none() {
    let src = r#"class A
{
    void Run()
    {
#if FAST
        var store = new FastStore();
#else
        var store = new SlowStore();
#endif
        store.Save();
        Each((Cart c) => c.Close()); Each((Order c) => c.Close());
    }
}
"#;
    assert_eq!(typed(src), Vec::<String>::new());
}

#[test]
fn a_type_parameter_is_no_class_of_that_name() {
    let src = r#"class Store<Order, TKey> where TKey : IKey
{
    private readonly List<Order> _rows;
    public Order Row { get; set; }
    public Order Find(TKey key, Order row) { row.Close(); key.Check(); Row.Close(); return row; }
    public Other Give<Other>(Other other) where Other : class, IEntity, new() { other.Touch(); return other; }
}
class Plain { void Run(Order order) { order.Close(); } }
"#;
    assert_eq!(typed(src), ["5: key = IKey", "6: other = IEntity", "8: order = Order"]);
    // What is bound to one type is returned as that type.
    assert_eq!(facts(FILE, src, fact::RETURNS), ["Store.Give 6: IEntity = "]);
    assert_eq!(facts(FILE, src, fact::FIELD), Vec::<String>::new());
}

#[test]
fn methods_return_what_is_left_without_the_task() {
    let src = r#"interface IStore
{
    Order Get(int id);
    Task<Order?> GetAsync(int id);
    ValueTask<Shop.Order> Quick();
    Task<ActionResult<Order>> Answer();
    ActionResult<Order> Now();
    Task Save();
    Task<int> Count();
    string Name();
    List<Order> All();
    Task<IReadOnlyList<Order>> AllAsync();
    IActionResult Page();
    Order[] Some();
    void Close();
}
"#;
    assert_eq!(
        facts(FILE, src, fact::RETURNS),
        [
            "IStore.Get 3: Order = ",
            "IStore.GetAsync 4: Order = Task",
            "IStore.Quick 5: Shop.Order = ValueTask",
            "IStore.Answer 6: Order = ActionResult",
            "IStore.Now 7: Order = ActionResult",
        ]
    );
}

#[test]
fn what_an_extension_method_extends_is_an_ordinary_parameter() {
    let src = r#"public static class Extensions
{
    public static IServiceCollection AddCatalog(this IServiceCollection services, Options options)
    {
        services.AddOptions();
        return services;
    }
    public static string Slug(this string text) => text.Trim();
    public static int Total<T>(this IEnumerable<T> rows) => rows.Count();
}
"#;
    assert_eq!(
        facts(FILE, src, fact::TYPED),
        [
            "Extensions.AddCatalog 5: services = IServiceCollection",
            "Extensions.Total 9: rows = IEnumerable",
        ]
    );
}

#[test]
fn a_minimal_api_handler_and_the_top_level_have_their_names() {
    let src = r#"using Orders = Shop.Data.OrderStore;
using static Shop.Tools;
var builder = WebApplication.CreateBuilder(args);
builder.AddDefaults();
var app = builder.Build();
app.MapGet("/orders/{id}", async (int id, Orders orders, [FromServices] ICart cart) => await orders.Find(id, cart.Name()));
app.MapPost("/orders", Create);
app.Run();
static async Task<Order> Create(Order order, global::Shop.Data.CartStore store)
{
    store.Save(order);
    return order;
}
"#;
    assert_eq!(
        typed(src),
        [
            "4: builder = WebApplication.CreateBuilder()",
            "5: builder = WebApplication.CreateBuilder()",
            "6: cart = ICart",
            "6: orders = Shop.Data.OrderStore",
            "11: store = Shop.Data.CartStore",
        ]
    );
}

#[test]
fn numbers_texts_and_lists_of_them_have_no_fact() {
    let src = r#"class A
{
    public Guid Id { get; set; }
    public Dictionary<string, int> Counts { get; set; }
    public System.DateTime Made { get; set; }
    void Run(string name, int? count, List<string> names, (int, int) pair, dynamic any)
    {
        name.Trim(); count.ToString(); names.Add(name); pair.Go(); any.Go(); Id.ToString(); Counts.Clear();
        Made.Go();
    }
}
"#;
    assert_eq!(typed(src), Vec::<String>::new());
    assert_eq!(facts(FILE, src, fact::FIELD), Vec::<String>::new());
}

#[test]
fn a_file_that_is_too_deep_to_read_says_nothing_of_its_names() {
    let src = |levels: usize, texts: usize| {
        format!(
            "class A {{ void Run(Cart cart) {{ cart.Open(\"a\"{}); {}{} }} }}\n",
            " + \"b\"".repeat(texts),
            "if (a) { ".repeat(levels),
            "}".repeat(levels)
        )
    };
    assert_eq!(typed(&src(20, 300)), ["1: cart = Cart"]);
    assert_eq!(typed(&src(200, 1)), Vec::<String>::new());
}

#[test]
fn one_fact_for_a_line_and_a_name() {
    let src = "class A { void Run(Cart cart) { cart.Open(); cart.Close(cart.Lines.First()); } }\n";
    let parsed = parse(FILE, src);
    let typed: Vec<_> = parsed.facts.iter().filter(|f| f.kind == fact::TYPED).collect();
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].detail, "Cart");
}

#[test]
fn a_setter_gets_a_value_of_the_type_of_the_property() {
    let src = r#"class A
{
    public Order Order { get => order; set { value.Check(); order = value; } }
    private Order order;
    Cart this[int index] { get { return carts.At(index); } }
    Carts carts;
}
"#;
    assert_eq!(typed(src), ["3: value = Order", "5: carts = Carts"]);
}
