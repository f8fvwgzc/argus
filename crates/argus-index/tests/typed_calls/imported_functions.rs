//! Functions that are called by their name alone and stand elsewhere: a static import of
//! Java, a function at the top of a file of Kotlin, `using static` of C#.

use super::calls;

const NONE: [&str; 0] = [];

// ---------------------------------------------------------------------------
// Java
// ---------------------------------------------------------------------------

const MONEY: (&str, &str) = (
    "util/Money.java",
    r#"package shop.util;
public final class Money {
  public static long roundUp(long cents) { return cents; }
  public static String shown(long cents) { return ""; }
  public long keptBack() { return 0; }
}
"#,
);

/// It has the same functions, so that their names alone say nothing.
const OLD_MONEY: (&str, &str) = (
    "old/OldMoney.java",
    r#"package shop.old;
public final class OldMoney {
  public static long roundUp(long cents) { return cents; }
  public static String shown(long cents) { return ""; }
  public long keptBack() { return 0; }
}
"#,
);

const ORDERS: (&str, &str) = (
    "test/Orders.java",
    r#"package shop.test;
public class Orders {
  public static Order anOrder(long id) { return new Order(); }
}
class Order {
  public void shipAll() {}
}
class Parcel {
  public void shipAll() {}
}
"#,
);

/// What the method `run` of a class calls. `head` is what stands behind the name of the
/// class, and `more` what stands beside the method.
fn java(imports: &str, head: &str, more: &str, body: &str) -> Vec<String> {
    let text = format!(
        "package shop.web;\n{imports}\npublic class Page {head} {{\n  {more}\n  void run() {{\n    {body}\n  }}\n}}\n"
    );
    let base = (
        "web/Base.java",
        "package shop.web;\npublic class Base {\n  void closeAll() {}\n}\n",
    );
    calls(&[MONEY, OLD_MONEY, ORDERS, base, ("web/Page.java", &text)], "Page.run")
}

#[test]
fn java_a_static_import_says_whose_function_is_called() {
    let one = "import static shop.util.Money.roundUp;";
    let all = "import static shop.util.Money.*;";
    let old = "import static shop.old.OldMoney.*;";
    assert_eq!(java(one, "", "", "roundUp(1);"), ["static Money.roundUp"]);
    assert_eq!(java(all, "", "", "roundUp(1);"), ["static Money.roundUp"]);
    assert_eq!(java(old, "", "", "shown(1);"), ["static OldMoney.shown"]);
    // The one that is imported by its name comes first, and of two others none is chosen.
    let both = format!("{one}\n{old}");
    assert_eq!(java(&both, "", "", "roundUp(1);"), ["static Money.roundUp"]);
    assert_eq!(java(&both, "", "", "shown(1);"), ["static OldMoney.shown"]);
    let both = format!("{all}\n{old}");
    assert_eq!(java(&both, "", "", "roundUp(1);"), ["unresolved unresolved:roundUp"]);
    // Nothing imports it, or only the types of the class are.
    let unsaid = ["unresolved unresolved:roundUp"];
    assert_eq!(java("", "", "", "roundUp(1);"), unsaid);
    assert_eq!(java("import shop.util.Money.*;", "", "", "roundUp(1);"), unsaid);
    // What is called on an object is not brought in.
    assert_eq!(java(all, "", "", "keptBack();"), ["unresolved unresolved:keptBack"]);
}

#[test]
fn java_what_the_class_has_comes_before_an_import() {
    let one = "import static shop.util.Money.roundUp;";
    let own = "long roundUp(long cents) { return 1; }";
    assert_eq!(java(one, "", own, "roundUp(1);"), ["static Page.roundUp"]);
    // The base is of the repository and has none, and of another one that is not known.
    assert_eq!(java(one, "extends Base", "", "roundUp(1);"), ["static Money.roundUp"]);
    assert_eq!(
        java(one, "extends LibraryPage", "", "roundUp(1);"),
        ["inferred Money.roundUp"]
    );
}

#[test]
fn java_what_the_base_of_an_object_has_is_not_known() {
    let one = "import static shop.util.Money.roundUp;";
    let text = format!(
        "package shop.web;\n{one}\npublic class Page {{\n  void run() {{\n    show(new Listener() {{\n      public void clicked() {{ roundUp(1); }}\n    }});\n    show(() -> roundUp(2));\n  }}\n}}\n"
    );
    let files = [MONEY, ("web/Page.java", text.as_str())];
    assert_eq!(calls(&files, "run.clicked"), ["inferred Money.roundUp"]);
    assert_eq!(calls(&files, "Page.run"), ["static Money.roundUp"]);
}

#[test]
fn java_a_function_that_is_imported_from_a_library_is_none_of_the_repository() {
    let one = "import static org.lib.Rounds.anOrder;";
    assert_eq!(java(one, "", "", "anOrder(1);"), NONE);
    // The function that makes the code of the class wrote is not in the source.
    let made = "import static shop.util.Money.anOrder;";
    assert_eq!(java(made, "", "", "anOrder(1);"), NONE);
    // The file of a function of Kotlin is a class for Java: that stays a match by name.
    let text = "package shop.web;\nimport static shop.text.TextKt.slugged;\nclass Page {\n  void run() { slugged(\"a\"); }\n}\n";
    let files = [TEXT, ("web/Page.java", text)];
    assert_eq!(calls(&files, "Page.run"), ["inferred Text.slugged"]);
}

#[test]
fn java_what_an_imported_function_gives_has_its_type() {
    let one = "import static shop.test.Orders.anOrder;";
    assert_eq!(
        java(one, "", "", "anOrder(1).shipAll();"),
        ["static Order.shipAll", "static Orders.anOrder"]
    );
}

// ---------------------------------------------------------------------------
// Kotlin
// ---------------------------------------------------------------------------

const TEXT: (&str, &str) = (
    "text/Text.kt",
    r#"package shop.text

import shop.model.Order

fun slugged(text: String): String = text
fun titled(text: String): String = text
fun String.shortened(max: Int): String = take(max)
fun String.add(more: Int): String = this
fun Order.labelled(): String = ""
private fun hiddenOne() {}
"#,
);

/// The same functions in another package.
const WORDS: (&str, &str) = (
    "old/Words.kt",
    r#"package shop.old

import shop.model.Order

fun slugged(text: String): String = text
fun titled(text: String): String = text
fun String.shortened(max: Int): String = take(max)
fun Order.labelled(): String = ""
fun hiddenOne() {}
fun nearOne() {}
fun onDone() {}
fun savedAll() {}
"#,
);

const NEAR: (&str, &str) = (
    "web/Near.kt",
    "package shop.web\n\nimport shop.model.Parcel\n\nfun nearOne() {}\nfun onDone() {}\nfun Parcel.weighed() {}\n",
);

const MODEL: (&str, &str) = (
    "model/Order.kt",
    r#"package shop.model

class Order {
    companion object {
        fun emptyOne(): Order = Order()
    }
}

class Parcel

object Rates {
    fun rateOf(name: String): Int = 1
}
"#,
);

/// What the function `run` of a class calls.
fn kotlin(imports: &str, body: &str) -> Vec<String> {
    kotlin_in(imports, "", body)
}

/// The same in a class with this head.
fn kotlin_in(imports: &str, head: &str, body: &str) -> Vec<String> {
    let text = format!(
        "package shop.web\n\nimport shop.model.Order\nimport shop.model.Parcel\n{imports}\n\nclass Page{head} {{\n    fun savedAll() {{}}\n    fun run(order: Order, parcel: Parcel, all: List<String>, any: Any) {{\n        {body}\n    }}\n}}\n"
    );
    calls(
        &[MONEY, OLD_MONEY, TEXT, WORDS, NEAR, MODEL, ("web/Page.kt", &text)],
        "Page.run",
    )
}

#[test]
fn kotlin_an_import_says_which_function_is_called() {
    for (import, call, want) in [
        ("import shop.text.slugged", "slugged(\"a\")", "static Text.slugged"),
        ("import shop.text.*", "slugged(\"a\")", "static Text.slugged"),
        (
            "import shop.old.titled as heading",
            "heading(\"a\")",
            "static Words.titled",
        ),
        ("import shop.util.Money.roundUp", "roundUp(1)", "static Money.roundUp"),
        ("import shop.util.Money.*", "roundUp(1)", "static Money.roundUp"),
        ("import shop.model.Rates.rateOf", "rateOf(\"a\")", "static Rates.rateOf"),
        (
            "import shop.model.Order.Companion.emptyOne",
            "emptyOne()",
            "static Order.emptyOne",
        ),
        // The one of the package needs no import. It comes before those of another, but the
        // arguments can lead to these.
        ("", "nearOne()", "static Near.nearOne"),
        ("import shop.old.*", "nearOne()", "inferred Near.nearOne"),
        ("import shop.old.nearOne", "nearOne()", "inferred Words.nearOne"),
        ("", "slugged(\"a\")", "unresolved unresolved:slugged"),
        (
            "import shop.text.*\nimport shop.old.*",
            "slugged(\"a\")",
            "unresolved unresolved:slugged",
        ),
        // What is private to another file is not brought in.
        (
            "import shop.text.*\nimport shop.old.*",
            "hiddenOne()",
            "static Words.hiddenOne",
        ),
        // The class has one itself.
        ("import shop.old.*", "savedAll()", "static Page.savedAll"),
    ] {
        assert_eq!(kotlin(import, call), [want], "{import} {call}");
    }
    assert_eq!(kotlin("import org.lib.slugged", "slugged(\"a\")"), NONE);
}

#[test]
fn kotlin_what_a_base_can_have_is_a_guess() {
    let import = "import shop.text.slugged";
    let run = |head: &str| kotlin_in(import, head, "slugged(\"a\")");
    assert_eq!(run(" : LibraryPage()"), ["inferred Text.slugged"]);
    assert_eq!(
        kotlin_in("", " : LibraryPage()", "nearOne()"),
        ["inferred Near.nearOne"]
    );
}

#[test]
fn kotlin_a_property_that_holds_a_function_is_called_like_one() {
    assert_eq!(kotlin_in("", "(val onDone: () -> Unit)", "onDone()"), NONE);
    assert_eq!(
        kotlin_in("", "(val onDone: () -> Unit)", "all.forEach { onDone() }"),
        NONE
    );
    let base = (
        "web/Base.kt",
        "package shop.web\n\nopen class Base {\n    val onDone: () -> Unit = {}\n}\n",
    );
    let page = (
        "web/Page.kt",
        "package shop.web\n\nclass Page : Base() {\n    fun run() {\n        onDone()\n        nearOne()\n    }\n}\n",
    );
    assert_eq!(calls(&[NEAR, base, page], "Page.run"), ["static Near.nearOne"]);
}

#[test]
fn kotlin_what_another_place_can_have_too_is_a_guess() {
    // Both packages are imported alike, and one of them is not known here.
    let both = "import org.lib.*\nimport shop.text.*";
    assert_eq!(kotlin(both, "slugged(\"a\")"), ["inferred Text.slugged"]);
    // Every file has a `check` of Kotlin itself.
    let checks = (
        "web/Checks.kt",
        "package shop.web\n\nfun check(order: Order) {}\nfun checkedAll(order: Order) {}\n",
    );
    let main = |imports: &str, call: &str| {
        let text = format!("package shop.web\n{imports}\nfun main(order: Order) {{\n    {call}\n}}\n");
        calls(&[checks, ("web/Main.kt", &text)], "Main.main")
    };
    assert_eq!(main("", "check(order)"), ["inferred Checks.check"]);
    assert_eq!(main("", "checkedAll(order)"), ["static Checks.checkedAll"]);
    assert_eq!(main("import shop.web.check", "check(order)"), ["static Checks.check"]);
}

#[test]
fn kotlin_the_arguments_can_lead_to_a_function_further_away() {
    let titles = (
        "web/Titles.kt",
        "package shop.web\n\nimport shop.model.Order\n\nfun titled(order: Order) {}\nfun Order.labelled(size: Int) {}\n",
    );
    let main = |imports: &str, call: &str| {
        let text = format!(
            "package shop.web\nimport shop.model.Order\n{imports}\nfun main(order: Order) {{\n    {call}\n}}\n"
        );
        calls(&[TEXT, MODEL, titles, ("web/Main.kt", &text)], "Main.main")
    };
    assert_eq!(
        main("import shop.text.titled", "titled(\"a\")"),
        ["inferred Text.titled"]
    );
    assert_eq!(main("import shop.text.*", "titled(order)"), ["inferred Titles.titled"]);
    assert_eq!(
        main("import shop.text.labelled", "order.labelled()"),
        ["inferred Order.labelled"]
    );
    // One function that is imported in two ways is one function.
    let twice = "import shop.text.slugged\nimport shop.text.*";
    assert_eq!(main(twice, "slugged(\"a\")"), ["static Text.slugged"]);
}

#[test]
fn kotlin_a_function_in_a_function_is_as_unsure_as_that() {
    let page = |head: &str| {
        let text = format!(
            "package shop.web\n\nclass Page{head} {{\n    fun run() {{\n        fun innerOne() {{\n            nearOne()\n        }}\n        innerOne()\n    }}\n}}\n"
        );
        calls(&[NEAR, ("web/Page.kt", &text)], "run.innerOne")
    };
    assert_eq!(page(""), ["static Near.nearOne"]);
    assert_eq!(page(" : LibraryPage()"), ["inferred Near.nearOne"]);
}

#[test]
fn kotlin_what_the_base_of_an_object_has_is_not_known() {
    let text = r#"package shop.web

class Page {
    val listener = object : Listener() {
        override fun clicked() { nearOne() }
    }
    fun run() {
        show(object : Listener() {
            override fun pressed() { nearOne() }
        })
    }
    override fun toString(): String = nearOne()
}
"#;
    let files = [NEAR, ("web/Page.kt", text)];
    assert_eq!(calls(&files, "Page.clicked"), ["inferred Near.nearOne"]);
    assert_eq!(calls(&files, "run.pressed"), ["inferred Near.nearOne"]);
    assert_eq!(calls(&files, "Page.toString"), ["static Near.nearOne"]);
    // Here the function is one that the class has from its base.
    let base = (
        "web/Base.kt",
        "package shop.web\n\nopen class Base {\n    open fun clicked() {}\n}\n",
    );
    let page = (
        "web/Page.kt",
        "package shop.web\n\nclass Page : Base() {\n    override fun clicked() { nearOne() }\n}\n",
    );
    assert_eq!(calls(&[NEAR, base, page], "Page.clicked"), ["static Near.nearOne"]);
}

#[test]
fn kotlin_a_function_of_a_script_is_a_match_by_name_alone() {
    let build = ("app/build.gradle.kts", "fun versionOf(name: String) = name\n");
    let main = ("app/Main.kt", "fun main() {\n    versionOf(\"a\")\n    helpAll()\n}\n");
    let help = ("app/Help.kt", "fun helpAll() {}\n");
    assert_eq!(
        calls(&[build, main, help], "Main.main"),
        ["inferred gradle.versionOf", "static Help.helpAll"]
    );
}

#[test]
fn kotlin_in_a_lambda_a_name_can_be_one_of_its_receiver() {
    let import = "import shop.text.slugged";
    assert_eq!(kotlin(import, "all.forEach { slugged(it) }"), ["inferred Text.slugged"]);
    assert_eq!(kotlin("", "all.forEach { nearOne() }"), ["inferred Near.nearOne"]);
    assert_eq!(kotlin("", "all.forEach { savedAll() }"), ["inferred Page.savedAll"]);
    // Here it most often is one.
    assert_eq!(
        kotlin("", "any.apply { savedAll() }"),
        ["unresolved unresolved:savedAll"]
    );
}

#[test]
fn kotlin_a_label_says_whose_function_is_called() {
    let text = r#"package shop.web

class Page(val store: Store) {
    fun load() {}
    inner class Row(val fill: () -> Unit) {
        fun load() {}
        fun show() {
            listOf(1).forEach { this@Page.load() }
        }
        fun save() {
            listOf(1).forEach { this@Page.store.load() }
        }
        fun copy() = Row { load() }
    }
}

fun Page.shown() {
    listOf(1).forEach { this@shown.load() }
}

class Store {
    fun load() {}
}
"#;
    let files = [("web/Page.kt", text)];
    assert_eq!(calls(&files, "Row.show"), ["static Page.load"]);
    assert_eq!(calls(&files, "Row.save"), ["static Store.load"]);
    // A lambda that is given to `shown` could have this label too.
    assert_eq!(calls(&files, "Page.shown"), ["inferred Page.load"]);
    assert!(calls(&files, "Row.copy").contains(&"inferred Row.load".to_string()));
}

#[test]
fn kotlin_a_function_that_is_added_to_a_type_is_the_one_that_is_imported() {
    let import = "import shop.text.labelled\nimport shop.text.shortened";
    assert_eq!(kotlin(import, "order.labelled()"), ["static Order.labelled"]);
    assert_eq!(kotlin("", "parcel.weighed()"), ["static Parcel.weighed"]);
    // What it is called on is not written, or is of a library.
    assert_eq!(
        kotlin(import, "all.first().shortened(3)"),
        ["inferred String.shortened"]
    );
    assert_eq!(kotlin("import shop.text.add", "all.first().add(3)"), NONE);
    assert_eq!(kotlin("", "any.shortened(3)"), ["unresolved unresolved:shortened"]);
    // It is added to another type.
    assert_eq!(kotlin(import, "parcel.labelled()"), NONE);
}

#[test]
fn kotlin_the_code_of_an_added_function_is_in_that_type() {
    let order = (
        "model/Order.kt",
        "package shop.model\n\nclass Order {\n    fun totalOf(): Int = 1\n}\n",
    );
    let prices = (
        "web/Prices.kt",
        r#"package shop.web

import shop.model.Order

fun totalOf(): Int = 2
fun nearOne() {}
fun Order.taxed(): Int = totalOf()
fun Order.near() = nearOne()
fun String.near() = nearOne()
"#,
    );
    let files = [order, prices];
    assert_eq!(calls(&files, "Order.taxed"), ["static Order.totalOf"]);
    assert_eq!(calls(&files, "Order.near"), ["static Prices.nearOne"]);
    // What the function has itself comes first.
    let own = (
        "web/Prices.kt",
        "package shop.web\n\nimport shop.model.Order\n\nfun Order.taxed(totalOf: () -> Int): Int = totalOf()\n",
    );
    assert_eq!(calls(&[order, own], "Order.taxed"), NONE);
}

#[test]
fn kotlin_a_function_can_be_called_like_a_class() {
    let shapes = (
        "shapes/Shapes.kt",
        r#"package shop.shapes

class Amount(val cents: Long)
fun Amount(text: String): Amount = Amount(text.toLong())
interface Shape
fun Shape(name: String): Shape = object : Shape {}
fun Greeting(name: String) {}
"#,
    );
    let user = |call: &str| {
        let text = format!("package shop.web\n\nimport shop.shapes.*\n\nfun main() {{\n    {call}\n}}\n");
        calls(&[shapes, ("web/Main.kt", &text)], "Main.main")
    };
    assert_eq!(user("Greeting(\"a\")"), ["static Shapes.Greeting"]);
    assert_eq!(user("Shape(\"a\")"), ["static Shapes.Shape"]);
    assert_eq!(user("Amount(\"3\")"), ["unresolved unresolved:Amount"]);
}

#[test]
fn kotlin_a_function_that_is_written_for_each_platform_is_not_chosen() {
    let common = (
        "src/common/Clock.kt",
        "package shop.clock\n\nexpect fun timeNow(): Long\n",
    );
    let jvm = (
        "src/jvm/Clock.kt",
        "package shop.clock\n\nactual fun timeNow(): Long = 1\n",
    );
    let native = (
        "src/native/Clock.kt",
        "package shop.clock\n\nactual fun timeNow(): Long = 2\n",
    );
    let main = (
        "src/common/Main.kt",
        "package shop\n\nimport shop.clock.timeNow\n\nfun main() {\n    timeNow()\n}\n",
    );
    assert_eq!(
        calls(&[common, jvm, native, main], "Main.main"),
        ["unresolved unresolved:timeNow"]
    );
}

// ---------------------------------------------------------------------------
// C#
// ---------------------------------------------------------------------------

const CS_MONEY: (&str, &str) = (
    "Util/Money.cs",
    r#"namespace Shop.Util;
public static class Money
{
    public static decimal RoundUp(decimal value) => value;
    static decimal Halved(decimal value) => value;
}
"#,
);

const CS_OLD: (&str, &str) = (
    "Old/OldMoney.cs",
    r#"namespace Shop.Old;
public static class OldMoney
{
    public static decimal RoundUp(decimal value) => value;
    public static decimal Halved(decimal value) => value;
    public static void Ensured(bool what) {}
}
"#,
);

const CS_CHECKS: (&str, &str) = (
    "Util/Checks.cs",
    "namespace Shop.Util;\npublic static class Checks\n{\n    public static void Ensured(bool what) {}\n}\n",
);

/// What the method `Run` of a class calls.
fn csharp(uses: &str, head: &str, more: &str, body: &str) -> Vec<String> {
    let text = format!(
        "{uses}\nnamespace Shop.Web;\npublic class Page{head}\n{{\n    {more}\n    public void Run()\n    {{\n        {body}\n    }}\n}}\n"
    );
    let shared = ("Web/Usings.cs", "global using static Shop.Util.Checks;\n");
    calls(
        &[CS_MONEY, CS_OLD, CS_CHECKS, shared, ("Web/Pages/Page.cs", &text)],
        "Page.Run",
    )
}

#[test]
fn csharp_using_static_says_whose_function_is_called() {
    let one = "using static Shop.Util.Money;";
    let old = "using static Shop.Old.OldMoney;";
    assert_eq!(csharp(one, "", "", "RoundUp(1);"), ["static Money.RoundUp"]);
    assert_eq!(csharp(old, "", "", "RoundUp(1);"), ["static OldMoney.RoundUp"]);
    // One file says it for all below its folder.
    assert_eq!(csharp("", "", "", "Ensured(true);"), ["static Checks.Ensured"]);
    let both = format!("{one}\n{old}");
    assert_eq!(csharp(&both, "", "", "RoundUp(1);"), ["unresolved unresolved:RoundUp"]);
    // A function is private that does not say more.
    assert_eq!(csharp(&both, "", "", "Halved(1);"), ["static OldMoney.Halved"]);
    // A class of a library can have one of that name too.
    let library = format!("using static System.Math;\n{one}");
    assert_eq!(csharp(&library, "", "", "RoundUp(1);"), ["inferred Money.RoundUp"]);
    // A namespace has no functions.
    assert_eq!(
        csharp("using Shop.Util;", "", "", "RoundUp(1);"),
        ["unresolved unresolved:RoundUp"]
    );
}

#[test]
fn csharp_what_the_class_has_comes_before_an_import() {
    let one = "using static Shop.Util.Money;";
    let own = "private decimal RoundUp(decimal value) => value;";
    assert_eq!(csharp(one, "", own, "RoundUp(1);"), ["static Page.RoundUp"]);
    // A property that holds a function is called like one.
    let held = "public Func<decimal, decimal> RoundUp { get; set; }";
    assert_eq!(csharp(one, "", held, "RoundUp(1);"), NONE);
    assert_eq!(
        csharp(one, " : LibraryPage", "", "RoundUp(1);"),
        ["inferred Money.RoundUp"]
    );
}
