//! Tables that a query reaches through the properties of a model, and the calls
//! on objects of a library that stand for a table.

mod used;

use used::used;

const CONTEXT: (&str, &str) = (
    "Data/ShopContext.cs",
    r#"using Microsoft.EntityFrameworkCore;
namespace Shop.Data;
public class ShopContext : DbContext
{
    public DbSet<Order> Orders { get; set; }
    public DbSet<Buyer> Buyers { get; set; }
    public DbSet<Line> Lines { get; set; }
    public DbSet<Product> Products { get; set; }

    protected override void OnModelCreating(ModelBuilder model)
    {
        model.Entity<Line>().ToTable("order_lines");
        model.Entity<Order>().OwnsOne(o => o.Address);
    }
}
"#,
);

const ORDER: (&str, &str) = (
    "Models/Order.cs",
    r#"namespace Shop.Models;
public class Order
{
    private readonly List<Line> lines = new();
    public int Id { get; set; }
    public string Note { get; set; }
    public DateTime Placed { get; set; }
    public int BuyerId { get; set; }
    public Buyer Buyer { get; }
    public Address Address { get; private set; }
    public IReadOnlyCollection<Line> Lines => lines.AsReadOnly();
    [NotMapped] public Product Draft { get; set; }
}
"#,
);

const OTHERS: (&str, &str) = (
    "Models/Others.cs",
    r#"namespace Shop.Models;
public class Buyer { public int Id { get; set; } public string Name { get; set; } }
public class Address { public string City { get; set; } }
public class Product { public int Id { get; set; } public decimal Price { get; set; } }
public class Line
{
    public int Id { get; set; }
    public int Units { get; set; }
    public Product Product { get; set; }
}
"#,
);

/// What the methods of a class with a context use beyond the table of `Orders`.
fn beyond_orders(methods: &str) -> Vec<String> {
    let queries = format!(
        "using Microsoft.EntityFrameworkCore;\nnamespace Shop.Queries;\n\
         public class OrderQueries(ShopContext context)\n{{\n{methods}\n}}\n"
    );
    let found = used(&[CONTEXT, ORDER, OTHERS, ("Queries/OrderQueries.cs", &queries)]);
    found.into_iter().filter(|u| !u.contains(" Orders ")).collect()
}

#[test]
fn included_properties_lead_to_their_tables() {
    let found = beyond_orders(
        r#"
    public Task<Order> One(int id) => context.Orders.Include(o => o.Lines).FirstOrDefaultAsync(o => o.Id == id);
    public Task<List<Order>> Deep() =>
        context.Orders.Include(o => o.Lines.Where(l => l.Units > 1)).ThenInclude(l => l.Product)
            .Include(o => o.Buyer).ToListAsync();
    public Task<List<Order>> Named() => context.Orders.Include("Lines.Product").ToListAsync();
    public Task<List<Order>> Computed(string name) => context.Orders.Include(name).ToListAsync();
    public Task<List<Order>> Owned() => context.Orders.Include(o => o.Address).ToListAsync();
    public Task<List<Order>> NotKept() => context.Orders.Include(o => o.Draft).ToListAsync();
"#,
    );
    assert_eq!(
        found,
        [
            "?r Buyers Deep",
            "?r Products Deep",
            "?r Products Named",
            "?r order_lines Deep",
            "?r order_lines Named",
            "?r order_lines One",
        ]
    );
}

#[test]
fn a_property_inside_a_query_leads_to_its_table() {
    let found = beyond_orders(
        r#"
    public Task<List<Order>> Of(string name) => context.Orders.Where(o => o.Buyer.Name == name).ToListAsync();
    public async Task<List<Sum>> Totals() =>
        await context.Orders.Select(o => new Sum(o.Id, o.Lines.Sum(l => l.Product.Price * l.Units))).ToListAsync();
    public Task<List<Buyer>> Who() => context.Orders.Select(o => o.Buyer).ToListAsync();
    public Task<bool> Both() => context.Orders.AnyAsync(o => o.Note != null && o.Lines.Any());
    // Columns, a text, a date and what is kept in the table itself.
    public Task<List<Order>> Own(string text) => context.Orders
        .Where(o => o.Note.Contains(text) && o.Placed.Year > 2000 && o.Address.City == text)
        .OrderBy(o => o.Placed).ToListAsync();
    // After the first one the rows are numbers, and after a list nothing is asked for.
    public Task<List<int>> Ids(Other x) => context.Orders.Select(o => o.Id).Where(o => o.Buyer.Name == "").ToListAsync();
    public List<Order> Later() => context.Orders.ToList().Where(o => o.Buyer.Name == "").ToList();
    // The `o` inside is another one.
    public Task<List<Order>> Hidden(List<Other> all) =>
        context.Orders.Where(o => all.Any(o => o.Buyer.Name == "")).ToListAsync();
"#,
    );
    assert_eq!(
        found,
        [
            "?r Buyers Of",
            "?r Buyers Who",
            "?r Products Totals",
            "?r order_lines Both",
            "?r order_lines Totals",
        ]
    );
}

#[test]
fn a_query_with_clauses_is_followed_like_one_with_calls() {
    let found = beyond_orders(
        r#"
    public IQueryable<Order> Of(string name) =>
        from o in context.Orders where o.Buyer.Name == name orderby o.Placed select o;
    public IQueryable<decimal> Prices() =>
        from o in context.Orders
        from l in o.Lines
        let p = l.Product
        where p.Price > 1 && o.Note.Length > 2
        select l.Units;
    public IQueryable<Buyer> Who() => from o in context.Orders select o.Buyer;
    public IQueryable<Order> Inside() =>
        from o in context.Orders where (from l in o.Lines where l.Product.Price > 1 select l).Any() select o;
    // Rows of something else, and names that are gone or are other ones.
    public IEnumerable<Other> Listed(List<Other> all) => from o in all where o.Buyer.Name == "" select o;
    public IQueryable<object> Grouped() =>
        from o in context.Orders group o by o.BuyerId into g where g.Buyer.Name == "" select g.Key;
    public IQueryable<Order> Joined(List<Other> all) =>
        from o in context.Orders join b in all on o.Id equals b.Id where b.Buyer.Name == "" select o;
"#,
    );
    assert_eq!(
        found,
        [
            "?r Buyers Of",
            "?r Buyers Who",
            "?r Products Inside",
            "?r Products Prices",
            "?r order_lines Inside",
            "?r order_lines Prices",
        ]
    );
}

#[test]
fn properties_loaded_later_and_rows_made_in_two_ways_are_seen() {
    let found = used(&[
        CONTEXT,
        ORDER,
        OTHERS,
        (
            "Repositories/Orders.cs",
            r#"using Microsoft.EntityFrameworkCore;
namespace Shop.Repositories;
public class OrderRepository
{
    private readonly ShopContext _context;
    public async Task<Order> Find(int id)
    {
        var order = await _context.Orders.FindAsync(id);
        await _context.Entry(order).Collection(o => o.Lines).LoadAsync();
        return order;
    }
    public void Buyer(Order order) => _context.Entry(order).Reference("Buyer").Load();
    public bool Known(Order order) => _context.Entry(order).Collection(o => o.Lines).IsLoaded;
    public void Make(bool known)
    {
        var buyer = known ? throw new InvalidOperationException() : new Buyer();
        _context.Add(buyer);
    }
}
"#,
        ),
    ]);
    assert_eq!(
        found,
        [
            "?r Buyers Buyer",
            "?r Orders Find",
            "?r order_lines Find",
            "?w Buyers Make",
        ]
    );
}

#[test]
fn the_users_of_identity_are_a_table() {
    // Nothing else in this file tells that it has to do with tables.
    let login = (
        "Services/Login.cs",
        "namespace Shop.Services;\npublic class Login(UserManager<AppUser> users)\n{\n    \
         public Task<AppUser> ByMail(string mail) => users.FindByEmailAsync(mail);\n}\n",
    );
    let account = (
        "Pages/Account.cs",
        r#"namespace Shop.Pages;
public class AccountController(UserManager<AppUser> users, SignInManager<AppUser> signIn, Cache<AppUser> cache)
{
    public Task<AppUser> Find(string name) => users.FindByNameAsync(name);
    public Task<List<AppUser>> All() => users.Users.Where(u => u.Active).ToListAsync();
    public Task Register(AppUser user, string password) => users.CreateAsync(user, password);
    public Task SignIn(Login login) => signIn.PasswordSignInAsync(login.Name, login.Password, false, false);
    // Looks at the user it gets, and at something else.
    public Task<string> Token(AppUser user) => users.GeneratePasswordResetTokenAsync(user);
    public Task<AppUser> Cached(string name) => cache.FindByNameAsync(name);
}
"#,
    );
    let user = (
        "Models/AppUser.cs",
        "namespace Shop.Models;\npublic class AppUser : IdentityUser { public bool Active { get; set; } }\n",
    );
    let context = |body: &str| {
        format!(
            "using Microsoft.AspNetCore.Identity.EntityFrameworkCore;\nnamespace Shop.Data;\n\
             public class UsersContext : IdentityDbContext<AppUser>\n{{\n{body}\n}}\n"
        )
    };
    let uses = |context: &str| used(&[("Data/UsersContext.cs", context), user, login, account]);
    assert_eq!(
        uses(&context("")),
        [
            "?r AspNetUsers All",
            "?r AspNetUsers ByMail",
            "?r AspNetUsers Find",
            "?r AspNetUsers SignIn",
            "?w AspNetUsers Register",
        ]
    );
    // What is written for the class is its table.
    let named = context(
        "    protected override void OnModelCreating(ModelBuilder b) { b.Entity<AppUser>().ToTable(\"members\"); }",
    );
    let found = uses(&named);
    assert!(
        found.len() == 5 && found.iter().all(|u| u.contains(" members ")),
        "{found:?}"
    );
}

#[test]
fn a_project_in_the_packages_of_a_library_has_repositories_of_its_own() {
    let uses = |package: &str| {
        let owner = format!(
            "package {package}.model;\nimport jakarta.persistence.*;\n\
             @Entity\n@Table(name = \"owners\")\npublic class Owner {{ @Id private Integer id; }}\n"
        );
        let repository = format!(
            "package {package}.model;\nimport org.springframework.data.jpa.repository.JpaRepository;\n\
             public interface Owners extends JpaRepository<Owner, Integer> {{ }}\n"
        );
        let resource = format!(
            "package {package}.web;\nimport {package}.model.Owner;\nimport {package}.model.Owners;\n\
             import org.springframework.data.redis.core.Keys;\n\
             class OwnerResource {{\n  private final Owners owners;\n  private final Keys keys;\n  \
             Owner add(Owner owner) {{ return owners.save(owner); }}\n  \
             Object all() {{ return owners.findAll(); }}\n  \
             Object other() {{ return keys.findAll(); }}\n}}\n"
        );
        used(&[
            ("src/model/Owner.java", &owner),
            ("src/model/Owners.java", &repository),
            ("src/web/OwnerResource.java", &resource),
        ])
    };
    let expected = uses("com.example.clinic");
    assert_eq!(expected.len(), 2, "{expected:?}");
    assert!(
        expected[0].ends_with("r owners all") && expected[1].ends_with("w owners add"),
        "{expected:?}"
    );
    assert_eq!(uses("org.springframework.samples.clinic"), expected);
}
