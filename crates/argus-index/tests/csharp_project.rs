//! What several files of one C# project say together: a context and the tables
//! its migrations make, and controllers and the pattern their routes follow.

use argus_core::schema::{SchemaOp, SchemaSource};
use argus_core::{fact, EdgeType, ParsedFile, ResolveInput, Resolved};
use std::collections::HashMap;

/// Files as (path, source). The first folder is the service.
fn resolved(files: &[(&str, &str)]) -> (ResolveInput, Resolved) {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let service = path.split('/').next().unwrap_or("");
        let parsed: ParsedFile = argus_index::parse_file(path, service, src.as_bytes(), "h")
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let found = argus_resolve::resolve(&input);
    (input, found)
}

/// `database: table, table` for each database, with a `?` behind a table that is
/// not certain.
fn databases(found: &Resolved) -> Vec<String> {
    let databases = found.schema.databases.iter();
    databases
        .map(|d| {
            let tables = d
                .tables
                .iter()
                .map(|t| format!("{}{}", t.name, if t.certain { "" } else { "?" }));
            format!("{}: {}", d.id(), tables.collect::<Vec<_>>().join(", "))
        })
        .collect()
}

/// `symbol method target` of every edge of one type, sorted.
fn edges((input, found): &(ResolveInput, Resolved), edge_type: EdgeType) -> Vec<String> {
    // `Clerk.Waiting` of `Shipping.Services.Clerk.Harbour.Shipping.Services.Clerk.Waiting`.
    let symbols = input.symbols.iter().map(|s| {
        let around = s.qualified_name.strip_suffix(&format!(".{}", s.name));
        let class = around.and_then(|a| a.rsplit('.').next());
        let is_method = s.kind == argus_core::kind::METHOD;
        let name = class.filter(|_| is_method).map(|class| format!("{class}.{}", s.name));
        (s.id.as_str(), name.unwrap_or_else(|| s.name.clone()))
    });
    let nodes = found.nodes.iter().map(|n| (n.id.as_str(), n.name.clone()));
    let names: HashMap<&str, String> = symbols.chain(nodes).collect();
    let name = |id: &String| names.get(id.as_str()).map_or("<unknown>", String::as_str);
    let of_type = found.edges.iter().filter(|e| e.edge_type == edge_type);
    let mut shown: Vec<String> = of_type
        .map(|e| format!("{} {} {}", name(&e.from), e.method, name(&e.to)))
        .collect();
    shown.sort();
    shown
}

// ---------------------------------------------------------------------------
// Contexts and their migrations
// ---------------------------------------------------------------------------

const CONTEXT: (&str, &str) = (
    "Shipping/Data/ShippingContext.cs",
    r#"
namespace Harbour.Shipping.Data;
public class ShippingContext : DbContext
{
    public DbSet<Parcel> Parcels { get; set; }
    public DbSet<Carrier> Carriers { get; set; }

    protected override void OnModelCreating(ModelBuilder builder)
    {
        builder.HasDefaultSchema("shipping");
        builder.ApplyConfiguration(new ParcelConfiguration());
    }
}
"#,
);

const CONFIGURATION: (&str, &str) = (
    "Shipping/Data/ParcelConfiguration.cs",
    r#"
namespace Harbour.Shipping.Data;
class ParcelConfiguration : IEntityTypeConfiguration<Parcel>
{
    public void Configure(EntityTypeBuilder<Parcel> builder)
    {
        builder.ToTable("parcels");
        builder.Property(p => p.Weight).HasColumnName("weight_in_grams");
    }
}
"#,
);

const CLASSES: (&str, &str) = (
    "Shipping/Model/Parcel.cs",
    r#"
namespace Harbour.Shipping.Model;
public class Parcel
{
    public int Id { get; set; }
    public int Weight { get; set; }
}
public class Carrier
{
    public int Id { get; set; }
    public string Name { get; set; }
}
"#,
);

const MIGRATION: (&str, &str) = (
    "Shipping/Data/Migrations/20240102030405_First.cs",
    r#"
namespace Harbour.Shipping.Data.Migrations
{
    public partial class First : Migration
    {
        protected override void Up(MigrationBuilder migrationBuilder)
        {
            migrationBuilder.EnsureSchema(name: "shipping");
            migrationBuilder.CreateTable(
                name: "parcels",
                schema: "shipping",
                columns: table => new
                {
                    Id = table.Column<int>(type: "integer", nullable: false),
                    weight_in_grams = table.Column<int>(type: "integer", nullable: false)
                },
                constraints: table => { table.PrimaryKey("PK_parcels", x => x.Id); });
            migrationBuilder.CreateTable(
                name: "carrier",
                schema: "shipping",
                columns: table => new
                {
                    Id = table.Column<int>(type: "integer", nullable: false),
                    Name = table.Column<string>(type: "text", nullable: false)
                });
        }
    }
}
"#,
);

/// The snapshot of a context in which each class has the table behind it.
fn snapshot(context: &str, schema: &str, tables: &[(&str, &str)]) -> String {
    let entity = |(class, table): &(&str, &str)| {
        format!(
            r#"
            modelBuilder.Entity("{class}", b =>
                {{
                    b.Property<int>("Id").HasColumnType("integer");
                    b.HasKey("Id");
                    b.ToTable("{table}", "{schema}");
                }});"#
        )
    };
    format!(
        r#"
namespace Harbour.Migrations
{{
    [DbContext(typeof({context}))]
    partial class {context}ModelSnapshot : ModelSnapshot
    {{
        protected override void BuildModel(ModelBuilder modelBuilder)
        {{
            modelBuilder.HasDefaultSchema("{schema}").HasAnnotation("ProductVersion", "8.0.0");
            {}
        }}
    }}
}}
"#,
        tables.iter().map(entity).collect::<String>()
    )
}

const CLERK: (&str, &str) = (
    "Shipping/Services/Clerk.cs",
    r#"
using Microsoft.EntityFrameworkCore;
namespace Harbour.Shipping.Services;
public class Clerk
{
    private readonly ShippingContext _context;
    public Clerk(ShippingContext context) { _context = context; }
    public async Task<List<Parcel>> Waiting() => await _context.Parcels.ToListAsync();
    public async Task<List<Carrier>> Everyone() => await _context.Carriers.ToListAsync();
}
"#,
);

const SNAPSHOT_PATH: &str = "Shipping/Data/Migrations/ShippingContextModelSnapshot.cs";
const PAIRS: &[(&str, &str)] = &[
    ("Harbour.Shipping.Model.Parcel", "parcels"),
    ("Harbour.Shipping.Model.Carrier", "carrier"),
];

#[test]
fn a_snapshot_says_which_class_has_which_table_and_no_more() {
    let src = r#"
[DbContext(typeof(ShippingContext))]
partial class ShippingContextModelSnapshot : ModelSnapshot
{
    protected override void BuildModel(ModelBuilder modelBuilder)
    {
        modelBuilder.HasDefaultSchema("shipping").HasAnnotation("ProductVersion", "8.0.0");
        modelBuilder.HasSequence("parcel_numbers");
        modelBuilder.Entity("Harbour.Parcel", b =>
            {
                b.Property<int>("Id").HasColumnType("integer");
                b.HasKey("Id");
                b.ToTable("parcels", "shipping", t => { t.HasCheckConstraint("CK_Id", "Id > 0"); });
                b.OwnsOne("Harbour.Address", "To", b1 =>
                    {
                        b1.Property<string>("City");
                        b1.ToTable("parcels", "shipping");
                    });
                b.OwnsMany("Harbour.Parcel+Stop", "Stops", b1 => { b1.ToTable("stops"); });
            });
        modelBuilder.Entity("Harbour.Carrier", b => { b.ToTable("Carrier", (string)null); });
        modelBuilder.Entity("Harbour.Account<string>", b => { b.ToTable("accounts"); });
        modelBuilder.Entity("Harbour.Express", b => { b.HasBaseType("Harbour.Parcel"); });
        modelBuilder.Entity("Harbour.Totals", b => { b.ToTable((string)null); b.ToView("totals"); });
        modelBuilder.Entity("Harbour.Parcel", b => { b.HasOne("Harbour.Carrier", "By").WithMany(); });
    }
}
"#;
    let parsed = argus_index::parse_file("Migrations/ShippingContextModelSnapshot.cs", "s", src.as_bytes(), "h");
    let parsed = parsed.unwrap().unwrap();
    let pairs = parsed.schema.iter().map(|site| {
        assert_eq!((site.source, site.certain), (SchemaSource::Snapshot, true));
        let SchemaOp::CreateTable(def) = &site.op else {
            panic!("{site:?}")
        };
        assert!(def.columns.is_empty() && def.keys.is_empty());
        assert_eq!(def.includes, [def.type_name.as_str()]);
        format!("{}: {} {}", site.line, def.type_name, def.name)
    });
    assert_eq!(
        pairs.collect::<Vec<_>>(),
        [
            "13: Harbour.Parcel shipping.parcels",
            "21: Harbour.Carrier Carrier",
            "22: Harbour.Account<string> shipping.accounts",
            "19: Harbour.Parcel.Stop shipping.stops",
        ]
    );
    // The types of its receivers and parameters, its base class and that `b` is a parameter
    // are noted as in every file.
    let is_noted = |kind: &str| [fact::TYPED, fact::REFERENCE, fact::INHERITS, fact::BOUND].contains(&kind);
    assert!(parsed.facts.iter().all(|f| is_noted(&f.kind)));
}

#[test]
fn a_context_and_its_migrations_are_one_database() {
    let snapshot = snapshot("ShippingContext", "shipping", PAIRS);
    let all = [
        CONTEXT,
        CONFIGURATION,
        CLASSES,
        MIGRATION,
        (SNAPSHOT_PATH, &snapshot),
        CLERK,
    ];
    let found = resolved(&all);
    assert_eq!(
        databases(&found.1),
        ["migrations:Shipping/Data/Migrations: shipping.carrier, shipping.parcels"]
    );
    assert_eq!(
        edges(&found, EdgeType::ReadsFrom),
        [
            "Carrier inferred shipping.carrier",
            "Clerk.Everyone inferred shipping.carrier",
            "Clerk.Waiting inferred shipping.parcels",
            "Parcel inferred shipping.parcels",
        ]
    );
    // The migrations say what the tables are, the classes only who has them.
    let parcels = &found.1.schema.databases[0].tables[1];
    let columns: Vec<&str> = parcels.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(columns, ["Id", "weight_in_grams"]);
    assert_eq!(parcels.place.file, MIGRATION.0);
    let models: Vec<&str> = parcels.models.iter().map(|m| m.file.as_str()).collect();
    assert_eq!(models, [CLASSES.0]);
}

#[test]
fn without_a_snapshot_nothing_says_that_they_belong_together() {
    let apart = [
        "migrations:Shipping/Data/Migrations: shipping.carrier, shipping.parcels",
        "models:Shipping: parcels, shipping.Carriers?",
    ];
    let files = [CONTEXT, CONFIGURATION, CLASSES, MIGRATION, CLERK];
    let found = resolved(&files);
    assert_eq!(databases(&found.1), apart);
    assert_eq!(
        edges(&found, EdgeType::ReadsFrom),
        [
            "Carrier inferred shipping.Carriers",
            "Clerk.Everyone inferred shipping.Carriers",
            "Clerk.Waiting inferred parcels",
            "Parcel inferred parcels",
        ]
    );
    // One that names no context is none of the tools.
    let written = snapshot("ShippingContext", "shipping", PAIRS).replace("[DbContext(typeof(ShippingContext))]", "");
    let found = resolved(&[&files[..], &[(SNAPSHOT_PATH, &written)]].concat());
    assert_eq!(databases(&found.1), apart);
}

#[test]
fn a_name_made_by_a_rule_stays_when_another_class_could_be_meant() {
    let snapshot = snapshot("ShippingContext", "shipping", PAIRS);
    let offer = "namespace Harbour.Shipping.Offers;\npublic class Carrier { public string Phone { get; set; } }\n";
    let found = resolved(&[
        CONTEXT,
        CONFIGURATION,
        CLASSES,
        ("Shipping/Offers/Carrier.cs", offer),
        MIGRATION,
        (SNAPSHOT_PATH, &snapshot),
    ]);
    // The name of the table of the parcels is written, that of the carriers is not.
    assert_eq!(
        databases(&found.1),
        [
            "migrations:Shipping/Data/Migrations: shipping.carrier, shipping.parcels",
            "models:Shipping: shipping.Carriers?",
        ]
    );
}

#[test]
fn a_class_that_has_moved_on_since_the_last_migration_keeps_the_name_it_writes() {
    let snapshot = snapshot("ShippingContext", "shipping", PAIRS);
    let renamed = CONFIGURATION.1.replace("\"parcels\"", "\"consignments\"");
    let found = resolved(&[
        CONTEXT,
        (CONFIGURATION.0, &renamed),
        CLASSES,
        MIGRATION,
        (SNAPSHOT_PATH, &snapshot),
        CLERK,
    ]);
    assert_eq!(
        databases(&found.1),
        [
            "migrations:Shipping/Data/Migrations: shipping.carrier, shipping.parcels",
            "models:Shipping: consignments",
        ]
    );
    assert_eq!(
        edges(&found, EdgeType::ReadsFrom)[2],
        "Clerk.Waiting inferred consignments"
    );
}

#[test]
fn two_contexts_with_their_own_migrations_stay_two_databases() {
    let moved = |text: &str| {
        let text = text.replace("Shipping", "Billing").replace("shipping", "billing");
        text.replace("Parcel", "Invoice").replace("parcels", "invoices")
    };
    let files = [CONTEXT, CONFIGURATION, CLASSES, MIGRATION, CLERK];
    let own = snapshot("ShippingContext", "shipping", PAIRS);
    let mut all: Vec<(String, String)> = Vec::new();
    for (path, text) in files.into_iter().chain([(SNAPSHOT_PATH, own.as_str())]) {
        all.push((format!("Harbour/{path}"), text.to_string()));
        all.push((format!("Harbour/{}", moved(path)), moved(text)));
    }
    let all: Vec<(&str, &str)> = all.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
    let found = resolved(&all);
    assert_eq!(
        databases(&found.1),
        [
            "migrations:Harbour/Billing/Data/Migrations: billing.carrier, billing.invoices",
            "migrations:Harbour/Shipping/Data/Migrations: shipping.carrier, shipping.parcels",
        ]
    );
    // Both have a class `Carrier`, and each clerk reads the table of its own context.
    assert_eq!(
        edges(&found, EdgeType::ReadsFrom),
        [
            "Clerk.Everyone inferred billing.carrier",
            "Clerk.Everyone inferred shipping.carrier",
            "Clerk.Waiting inferred billing.invoices",
            "Clerk.Waiting inferred shipping.parcels",
            "Invoice inferred billing.invoices",
            "Parcel inferred shipping.parcels",
        ]
    );
}

// ---------------------------------------------------------------------------
// The pattern of controllers without routes
// ---------------------------------------------------------------------------

const CONTROLLERS: (&str, &str) = (
    "Web/Controllers.cs",
    r#"
using Microsoft.AspNetCore.Mvc;
public class HomeController : Controller
{
    public IActionResult Index() => View();
    public IActionResult Privacy() => View();
}
public class ParcelController : Controller
{
    public IActionResult Index() => View();
    [HttpPost] public IActionResult Index(Filter filter) => View();
}
[Route("[controller]/[action]")]
public class CarrierController : Controller
{
    [HttpGet] public IActionResult Index() => View();
}
[Area("Office")]
public class ReportController : Controller
{
    public IActionResult Index() => View();
}
"#,
);

/// The routes of [`CONTROLLERS`] in an app that says `registered` about them.
fn routes(registered: &str) -> Vec<String> {
    let program = format!("var app = WebApplication.CreateBuilder(args).Build();\n{registered}\napp.Run();\n");
    let found = resolved(&[CONTROLLERS, ("Web/Program.cs", &program)]);
    let shown = edges(&found, EdgeType::ExposesApi);
    shown.iter().map(|e| e.replace("Controller.", " ")).collect()
}

#[test]
fn what_the_pattern_gives_a_value_for_is_left_out_of_the_route() {
    let short = [
        "Carrier Index static GET /Carrier/Index",
        "Home Index inferred ANY /",
        "Home Privacy inferred ANY /Home/Privacy",
        "Parcel Index inferred ANY /Parcel",
        "Parcel Index inferred POST /Parcel",
        "Report Index inferred ANY /Office/Report/Index",
    ];
    assert_eq!(routes("app.MapDefaultControllerRoute();"), short);
    let usual = r#"app.MapControllerRoute(name: "default", pattern: "{controller=Home}/{action=Index}/{id?}");"#;
    assert_eq!(routes(usual), short);
    let old =
        r#"app.UseEndpoints(e => { e.MapControllerRoute("default", "{controller=Home}/{action=Index}/{id?}"); });"#;
    assert_eq!(routes(old), short);
    // The pattern of an area is about the controllers of an area.
    let areas = r#"app.MapControllerRoute("areas", "{area:exists}/{controller=Home}/{action=Index}/{id?}");"#;
    let found = routes(areas);
    assert_eq!(found[1], "Home Index inferred ANY /Home/Index");
    assert_eq!(found[5], "Report Index inferred ANY /Office/Report");
    let one_area = |name: &str| {
        let pattern = "{controller=Report}/{action=Index}/{id?}";
        let app = format!(r#"app.MapAreaControllerRoute("a", "{name}", "{name}/{pattern}");"#);
        routes(&app)[5].clone()
    };
    assert_eq!(one_area("Office"), "Report Index inferred ANY /Office");
    assert_eq!(one_area("Shop"), "Report Index inferred ANY /Office/Report/Index");
}

#[test]
fn a_route_stays_whole_when_the_pattern_says_so_or_is_not_known() {
    for registered in [
        "app.MapControllers();",
        r#"app.MapControllerRoute("default", "{controller}/{action}/{id?}");"#,
        r#"app.MapControllerRoute("default", pattern);"#,
        r#"app.MapControllerRoute("blog", "blog/{*article}");"#,
        r#"if (isOld) { app.MapDefaultControllerRoute(); }"#,
    ] {
        let found = routes(registered);
        assert_eq!(found[1], "Home Index inferred ANY /Home/Index", "{registered}");
        assert_eq!(found[3], "Parcel Index inferred ANY /Parcel/Index", "{registered}");
    }
    // The pattern of another service is about the controllers there.
    let found = resolved(&[
        CONTROLLERS,
        (
            "Other/Program.cs",
            "var app = WebApplication.Create(args);\napp.MapDefaultControllerRoute();\n",
        ),
    ]);
    assert_eq!(
        edges(&found, EdgeType::ExposesApi)[1],
        "HomeController.Index inferred ANY /Home/Index"
    );
}

#[test]
fn a_client_finds_the_endpoint_by_both_ways_to_write_it() {
    let client = r#"
public class ParcelClient
{
    private readonly HttpClient http;
    public Task<string> Short() => http.GetStringAsync("/Parcel");
    public Task<string> Whole() => http.GetStringAsync("/Parcel/Index");
}
"#;
    let found = resolved(&[
        CONTROLLERS,
        (
            "Web/Program.cs",
            "var app = WebApplication.Create(args);\napp.MapDefaultControllerRoute();\n",
        ),
        ("Desk/ParcelClient.cs", client),
    ]);
    assert_eq!(
        edges(&found, EdgeType::CallsApi),
        [
            "ParcelClient.Short inferred ANY /Parcel",
            "ParcelClient.Whole inferred ANY /Parcel",
        ]
    );
}
