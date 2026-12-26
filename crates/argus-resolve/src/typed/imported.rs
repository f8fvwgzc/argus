//! What a name alone calls in Java, Kotlin and C# that the code has from elsewhere:
//! `roundUp(total)` with `import static shop.Money.roundUp;`, `slug(name)` with `import
//! shop.text.slug` or in the package of `slug`, `RoundUp(total)` with `using static
//! Shop.Money;`.
//!
//! What a type around the code has comes before all of these. So such a function is
//! certain only where every base of these types is of the repository.

use super::{extended, Hit, Member, Type, Typed, Value, BASES};
use crate::calls::bare_call;
use crate::dropped::in_family;
use crate::edges::Prov;
use crate::lookup::At;
use crate::symbols::Want;
use crate::types::Meant;
use argus_core::{kind, lang, SymbolRec};

/// Functions that every file of Kotlin has. Where a package has one of the same name too,
/// the arguments say which of them is called.
const OF_KOTLIN: &str = "
    TODO arrayListOf arrayOf arrayOfNulls assert booleanArrayOf buildList buildMap buildSet buildString
    byteArrayOf charArrayOf check checkNotNull compareBy compareByDescending compareValues compareValuesBy
    doubleArrayOf emptyArray emptyList emptyMap emptySequence emptySet error floatArrayOf generateSequence
    hashMapOf hashSetOf intArrayOf iterator lazy lazyOf linkedMapOf linkedSetOf listOf listOfNotNull longArrayOf
    mapOf maxOf minOf mutableListOf mutableMapOf mutableSetOf naturalOrder nullsFirst nullsLast print println
    readLine readln readlnOrNull repeat require requireNotNull reverseOrder run runCatching sequence sequenceOf
    setOf setOfNotNull shortArrayOf sortedMapOf sortedSetOf synchronized with";

/// What runs a lambda of Kotlin on a value that is its `this`, so that a bare name in it
/// is most often one of that value.
const WITH_OWN_THIS: [&str; 7] = [
    "apply",
    "buildList",
    "buildMap",
    "buildSet",
    "buildString",
    "run",
    "with",
];

/// What every class of Kotlin has and can `override`.
const OF_ANY: [&str; 3] = ["equals", "hashCode", "toString"];

/// The places that a file has a function from, for which the flag tells whether an import
/// names it, each with the name there.
type Places<'n> = (bool, Vec<(&'n str, &'n str)>);

/// A type that something is called on, with its symbol when it is of the repository.
type On<'s, 'a> = (&'s str, Option<&'a SymbolRec>);

/// Types that some code has the members of, with all that they are made from.
#[derive(Default)]
struct Reach<'a> {
    types: Vec<&'a SymbolRec>,
    /// A base of one of them is not of the repository, or not surely.
    is_open: bool,
}

impl<'a> Typed<'_, 'a> {
    /// The function that `name()` calls which no type around the code has.
    pub(super) fn imported(&self, caller: &'a SymbolRec, at: At, name: &str) -> Member<'a> {
        let (function, is_sure) = match self.brought_in(caller, at.file, name) {
            Meant::One(function, is_sure) => (function, is_sure),
            Meant::Several(_) => return Member::Several,
            Meant::Outside => return Member::Outside,
            Meant::Unclear => return Member::Unwritten,
        };
        let around = self.types_around(caller);
        // A property that holds a function is called like one. In Java none is.
        if self.resolver.ix.lang_name(at.file) != lang::JAVA && self.has_property(&around, name) {
            return Member::Outside;
        }
        self.is(at, None, function, is_sure && !around.is_open)
    }

    /// `Money(3)`, by its `name` in the file, makes a `Money`. In Kotlin a function beside
    /// the class can be called so too, and only the arguments say which of them is meant.
    pub(super) fn made(&self, caller: &'a SymbolRec, at: At, class: &'a SymbolRec, name: &str) -> Member<'a> {
        let made = Member::Is(class, Prov::IMPORTED, None);
        if self.resolver.ix.lang_name(at.file) != lang::KOTLIN {
            return made;
        }
        match self.imported(caller, at, name) {
            // An interface has nothing that makes one.
            found @ Member::Is(..) if class.kind == kind::INTERFACE => found,
            Member::Is(..) | Member::Several => Member::Several,
            Member::Outside | Member::Unwritten => made,
        }
    }

    /// What `this@Page` of Kotlin is: the class of that name around the code, or what the
    /// function of that name around it is added to. `None` for the label of a lambda.
    pub(super) fn labelled(&self, user: &'a SymbolRec, label: &str) -> Option<Value<'a>> {
        let file = user.file_path.as_str();
        // `row { cell() }` in `fun Table.row()` has the same label.
        let is_sure = label.starts_with(char::is_uppercase);
        let mut scope = Some(user.qualified_name.as_str());
        while let Some(name) = scope {
            for around in self.resolver.ix.in_scope(file, name) {
                if around.name != label {
                    continue;
                }
                if Want::Type.admits(&around.kind) {
                    return Some(Value::Of(Type::plain(around, is_sure)));
                }
                if let Some(to) = extended(around, lang::KOTLIN) {
                    return Some(match self.of_type(around, file, to) {
                        Value::Of(ty) if !is_sure => Value::Of(Type { sure: false, ..ty }),
                        value => value,
                    });
                }
            }
            scope = name.rsplit_once('.').map(|(outer, _)| outer);
        }
        None
    }

    /// The label of the lambda of Kotlin that a bare name is called in: `forEach` of a
    /// receiver that is written down as `this@forEach`.
    pub(super) fn label_of_lambda<'n>(&self, caller: &'a SymbolRec, receiver: &'n str) -> Option<&'n str> {
        let label = receiver.strip_prefix("this@")?;
        let is_word = label.chars().all(|c| c.is_alphanumeric() || c == '_');
        (is_word && self.labelled(caller, label).is_none()).then_some(label)
    }

    /// What a bare name calls in a lambda of Kotlin with this `label`: what it calls outside
    /// of the lambda. That is a guess, since what runs the lambda can give it a `this` with
    /// a member of that name.
    pub(super) fn in_lambda(&self, caller: &'a SymbolRec, at: At, label: &str, name: &str) -> Member<'a> {
        let resolver = self.resolver;
        if WITH_OWN_THIS.contains(&label) || in_family(resolver.ix.family(at.file), name).is_some() {
            return Member::Unwritten;
        }
        let own = bare_call(resolver, caller, at, name).filter(|_| !self.is_of_receiver(caller, at, name));
        let member = match own {
            Some((found, prov)) => Member::Is(found, prov, None),
            None => match self.of_own_type(caller, at, name) {
                Member::Unwritten => self.of_bare_name(caller, at, name),
                found => found,
            },
        };
        match member {
            Member::Is(found, prov, _) => Member::Is(found, prov.weaker(Prov::INFERRED_HIGH), None),
            member => member,
        }
    }

    /// Whether `name` is one of the type that `fun Order.taxed()` of Kotlin is added to. That
    /// comes before what the file has, and behind what the function has itself.
    pub fn is_of_receiver(&self, caller: &'a SymbolRec, at: At, name: &str) -> bool {
        self.resolver.ix.lang_name(at.file) == lang::KOTLIN
            && extended(caller, lang::KOTLIN).is_some()
            && self.resolver.meanings.of(at, name).is_empty()
            && matches!(self.of_own_type(caller, at, name), Member::Is(..))
    }

    /// The function that the imports of a file or its package give a name: `Outside` for
    /// one that an import takes from a library, `Unclear` where nothing says it.
    fn brought_in(&self, caller: &SymbolRec, file: &str, name: &str) -> Meant<'a> {
        let is_kotlin = self.resolver.ix.lang_name(file) == lang::KOTLIN;
        let is_everywhere = || is_kotlin && OF_KOTLIN.split_whitespace().any(|known| known == name);
        let ranks = self.types.places(file, name);
        for (rank, (is_named, places)) in ranks.iter().enumerate() {
            let is_named = *is_named;
            let mut found: Vec<(&'a SymbolRec, bool)> = Vec::new();
            // Whether another place can have a function of that name too.
            let mut is_open = is_named && places.len() > 1;
            for place in places {
                match self.function_from(caller, file, *place, is_named) {
                    Hit::One(one, _) if found.iter().any(|(known, _)| known.id == one.id) => {}
                    Hit::One(one, is_sure) => found.push((one, is_sure)),
                    Hit::Several => return Meant::Several(Vec::new()),
                    Hit::Unclear => is_open = true,
                    Hit::Nothing => {}
                }
            }
            match found.as_slice() {
                // It is of a library, or it is made when the code is built.
                [] if is_named && places.iter().any(|(place, _)| !is_file_of_kotlin(place)) => return Meant::Outside,
                [] => {}
                [(only, is_sure)] => {
                    let behind = &ranks[rank + 1..];
                    let is_other = || {
                        is_kotlin && is_elsewhere(only, behind, |place| self.function_from(caller, file, place, false))
                    };
                    let is_only = !is_open && (is_named || !is_everywhere()) && !is_other();
                    return Meant::One(only, *is_sure && is_only);
                }
                _ => return Meant::Several(found.into_iter().map(|(one, _)| one).collect()),
            }
        }
        Meant::Unclear
    }

    /// The function `name` of the class or of the package with the whole name `place`:
    /// `Unclear` where that is of a library, or has a base of one.
    fn function_from(&self, caller: &SymbolRec, file: &str, (place, name): (&str, &str), is_named: bool) -> Hit<'a> {
        let language = self.resolver.ix.lang_name(file);
        // The members of a companion object are those of its class.
        let class = place.strip_suffix(".Companion").unwrap_or(place);
        match self.types.with_name(file, class) {
            Meant::One(class, is_sure) => match self.has(class, name) {
                Hit::One(found, is_found) if is_named || is_given(found, language) => {
                    Hit::One(found, is_sure && is_found)
                }
                Hit::One(..) => Hit::Nothing,
                hit => hit,
            },
            Meant::Several(classes) => {
                let has_none = |class: &&'a SymbolRec| matches!(self.has(class, name), Hit::Nothing);
                match classes.iter().all(has_none) {
                    true => Hit::Nothing,
                    false => Hit::Several,
                }
            }
            Meant::Outside | Meant::Unclear => {
                match self.types.function(file, (place, name), |s| is_seen(s, caller, file)) {
                    Meant::One(found, is_sure) => Hit::One(found, is_sure),
                    Meant::Several(_) => Hit::Several,
                    Meant::Outside | Meant::Unclear if self.types.is_package(place) => Hit::Nothing,
                    Meant::Outside | Meant::Unclear => Hit::Unclear,
                }
            }
        }
    }

    /// The function that an import or the package of a file of Kotlin adds to a type:
    /// `name.shorten(3)` with `import shop.text.shorten`. Where it is not known what it is
    /// called `on`, only an import that names it says something.
    pub(super) fn extension(
        &self,
        caller: &SymbolRec,
        at: At,
        on: Option<On<'_, 'a>>,
        name: &str,
    ) -> Option<Member<'a>> {
        let ix = self.resolver.ix;
        if ix.lang_name(at.file) != lang::KOTLIN {
            return None;
        }
        // `map.get(key)` on something is most often not the one `get` that is imported.
        if on.is_none() && in_family(ix.family(at.file), name).is_some() {
            return None;
        }
        let added_to = |s: &'a SymbolRec| match on {
            Some((ty, symbol)) => self.extends(s, lang::KOTLIN, ty, symbol),
            None => extended(s, lang::KOTLIN),
        };
        let look = |place| {
            let fits = |s: &'a SymbolRec| is_seen(s, caller, at.file) && added_to(s).is_some();
            match self.types.function(at.file, place, fits) {
                Meant::One(one, is_sure) => Hit::One(one, is_sure),
                Meant::Several(_) => Hit::Several,
                Meant::Outside | Meant::Unclear => Hit::Nothing,
            }
        };
        let ranks = self.types.places(at.file, name);
        for (rank, (is_named, places)) in ranks.iter().enumerate() {
            if !is_named && on.is_none() {
                break;
            }
            let mut found = Vec::new();
            for place in places {
                match look(*place) {
                    Hit::One(one, is_sure) => found.push((one, is_sure)),
                    Hit::Several => return Some(Member::Several),
                    Hit::Nothing | Hit::Unclear => {}
                }
            }
            match found.as_slice() {
                [] => {}
                [(only, is_sure)] => {
                    let is_added = on.is_some_and(|on| self.is_added_to(only, on, *is_named));
                    let is_sure = *is_sure && is_added && !is_elsewhere(only, &ranks[rank + 1..], look);
                    return Some(self.is(at, None, only, is_sure));
                }
                _ => return Some(Member::Several),
            }
        }
        None
    }

    /// Whether a function of Kotlin is surely the one that a call `on` this type means: it
    /// is added to the type itself, and the type has no such member, which would come
    /// first. One of a library has none where the function is imported by its name.
    fn is_added_to(&self, function: &'a SymbolRec, (ty, symbol): On<'_, 'a>, is_named: bool) -> bool {
        let Some(to) = extended(function, lang::KOTLIN).filter(|to| *to == ty) else {
            return false;
        };
        let Some(symbol) = symbol else { return is_named };
        let meant = self.types.named(function, &function.file_path, to);
        let mut reach = Reach::default();
        self.add_with_bases(&mut reach, symbol, BASES);
        matches!(meant, Meant::One(meant, true) if meant.id == symbol.id)
            && !reach.is_open
            && !self.has_property(&reach, &function.name)
    }

    /// The types that the code of `caller` has the members of without a receiver: those
    /// around it, and in `fun Order.near()` of Kotlin an `Order`.
    fn types_around(&self, caller: &'a SymbolRec) -> Reach<'a> {
        let ix = self.resolver.ix;
        let is_kotlin = ix.lang_name(&caller.file_path) == lang::KOTLIN;
        let mut reach = Reach::default();
        let mut scope = Some(caller.qualified_name.as_str());
        let mut is_in_method = false;
        while let Some(name) = scope {
            let mut is_method = false;
            for around in ix.in_scope(&caller.file_path, name) {
                if Want::Type.admits(&around.kind) {
                    self.add_with_bases(&mut reach, around, BASES);
                }
                if !matches!(around.kind.as_str(), kind::FUNCTION | kind::METHOD) {
                    continue;
                }
                // A method in a function is one of a `new Listener() { }`, which is no symbol.
                reach.is_open |= is_in_method || (is_kotlin && self.is_of_object(around));
                is_method |= around.kind == kind::METHOD;
                if is_kotlin && extended(around, lang::KOTLIN).is_some() {
                    match self.own_type(around) {
                        Some(ty) => self.add_with_bases(&mut reach, ty, BASES),
                        None => reach.is_open = true,
                    }
                }
            }
            is_in_method = is_method;
            scope = name.rsplit_once('.').map(|(outer, _)| outer);
        }
        reach
    }

    /// Whether a function of Kotlin is one of an `object : Listener { }` in a property: it
    /// says `override`, and no base of the class around it has such a function.
    fn is_of_object(&self, function: &'a SymbolRec) -> bool {
        if !has_word(function, "override") || OF_ANY.contains(&function.name.as_str()) {
            return false;
        }
        let bases = self.own_type(function).map_or(Vec::new(), |ty| self.bases_of(ty));
        let has_none = |base: &Meant<'a>| match base {
            Meant::One(base, _) => matches!(self.has(base, &function.name), Hit::Nothing),
            _ => false,
        };
        bases.iter().all(has_none)
    }

    fn add_with_bases(&self, reach: &mut Reach<'a>, ty: &'a SymbolRec, depth: u8) {
        if reach.types.iter().any(|known| known.id == ty.id) {
            return;
        }
        reach.types.push(ty);
        for base in self.bases_of(ty) {
            match base {
                Meant::One(base, true) if depth > 0 => self.add_with_bases(reach, base, depth - 1),
                _ => reach.is_open = true,
            }
        }
    }

    /// Whether one of the types has a property or a field of that name.
    fn has_property(&self, reach: &Reach<'a>, name: &str) -> bool {
        let parts = reach.types.iter().flat_map(|ty| self.types.parts(ty));
        let mut fields = parts.filter_map(|(part, _)| self.stated.members.get(part.id.as_str()));
        fields.any(|lists| {
            lists
                .iter()
                .any(|(names, _)| names.split(' ').any(|known| known == name))
        })
    }
}

/// Whether another function than `only` is in one of the places `behind` it. Kotlin calls
/// that one where the arguments do not fit the nearer one.
fn is_elsewhere<'a, 'n>(only: &SymbolRec, behind: &[Places<'n>], look: impl Fn((&'n str, &'n str)) -> Hit<'a>) -> bool {
    let mut places = behind.iter().flat_map(|(_, places)| places);
    places.any(|place| match look(*place) {
        Hit::One(other, _) => other.id != only.id,
        Hit::Several => true,
        Hit::Nothing | Hit::Unclear => false,
    })
}

/// `shop.text.TextKt`: Java has the functions of `Text.kt` as those of a class, which is
/// not followed here.
fn is_file_of_kotlin(place: &str) -> bool {
    place.ends_with("Kt")
}

/// Whether the code of `caller` in `file` can see a function of Kotlin: one of the tests
/// only from a test, and a private one or one of a script only in its own file.
fn is_seen(s: &SymbolRec, caller: &SymbolRec, file: &str) -> bool {
    let is_kept = || has_word(s, "private") || s.file_path.ends_with(".kts");
    (caller.is_test || !s.is_test) && (s.file_path == file || !is_kept())
}

/// Whether an import of everything that a class has brings this method in: only what is
/// `static`, and what is not private. In C# a method is private that does not say more.
fn is_given(method: &SymbolRec, language: &str) -> bool {
    let is_open = match language {
        lang::CSHARP => has_word(method, "public") || has_word(method, "internal"),
        _ => !has_word(method, "private"),
    };
    is_open && has_word(method, "static")
}

/// Whether a word stands in front of the name of a function, as `static` does.
fn has_word(s: &SymbolRec, word: &str) -> bool {
    let is_name = |at: &usize| s.signature[at + s.name.len()..].starts_with(['(', '<']);
    let mut places = s.signature.match_indices(s.name.as_str()).map(|(at, _)| at);
    let before = &s.signature[..places.find(is_name).unwrap_or(0)];
    before.split_whitespace().any(|known| known == word)
}
