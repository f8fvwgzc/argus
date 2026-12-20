//! Names that say nothing about which symbol is meant.
//!
//! `x.get()` on an `x` whose type the source does not name is a dictionary, a
//! cache or an HTTP client: that one class of the repository has a method
//! `get` is no reason to think of it. The same goes for what the standard
//! library and the built-in types of a language define (`unwrap`, `setenv`,
//! `forEach`). A call like that is never matched by its name alone; it is in
//! the graph only when the source says what is called (`self`, the same file,
//! an import, a receiver that names the type). [`dropped_name`] is that rule,
//! public so that an answer can say which calls the graph does not have.

use crate::symbols::family_of;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// Why a call to a name is not matched by the name alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Under four letters. In TypeScript and JavaScript this counts for a bare
    /// name as well (`t("title")`), unless the file defines or imports it.
    Short,
    /// One of the names that classes of every kind have (`get`, `run`, `close`).
    Common,
    /// A member of the standard library or of a built-in type of the language.
    Standard,
}

/// Whether a call to `name` on an object of unknown type is left out of the
/// graph, in a file of `lang` (one of `argus_core::lang`). Calls only match
/// symbols of their own family of languages, so the language of the file that
/// defines a symbol called `name` gives the same answer as that of the caller.
pub fn dropped_name(lang: &str, name: &str) -> Option<Dropped> {
    in_family(family_of(lang), name)
}

/// [`dropped_name`] for a family of languages.
pub(crate) fn in_family(family: &str, name: &str) -> Option<Dropped> {
    let listed = |list: &str| NAMES.get(list).is_some_and(|names| names.contains(name));
    if name.len() < 4 {
        Some(Dropped::Short)
    } else if listed("") {
        Some(Dropped::Common)
    } else if listed(family) || (family == "python" && name.starts_with("__") && name.ends_with("__")) {
        // Every Python object has the methods with two underscores around the name.
        Some(Dropped::Standard)
    } else {
        None
    }
}

/// The lists by family of languages, the common names under "".
///
/// They are not complete: they hold what real code calls on objects the source
/// does not name the type of, where a class of the project with such a method
/// is most often not the one meant. A name that projects do use for their own
/// (`search`, `execute`, `finish`) is in none, although a library has it too,
/// because its calls are right more often than not.
static NAMES: LazyLock<HashMap<&str, HashSet<&str>>> = LazyLock::new(|| {
    let lists = [
        ("", COMMON),
        ("rust", RUST),
        ("python", PYTHON),
        ("script", SCRIPT),
        ("go", GO),
        ("jvm", JVM),
        ("csharp", CSHARP),
        ("c", C),
        ("ruby", RUBY),
    ];
    lists
        .map(|(family, names)| (family, names.split_whitespace().collect()))
        .into()
});

/// What classes of every kind have, in every language.
const COMMON: &str = "
    add all append close copy count decode dict encode endswith extend filter first format get index items join json
    keys lower open pop read replace run set sort split start startswith stop strip update upper values write
";

/// `std` (strings, slices, iterators, `Option` and `Result`, conversions, files and
/// paths, processes, threads, locks and atomics), `serde` and `regex`.
const RUST: &str = "
    ancestors and_modify and_then arg0 args as_bytes as_deref as_deref_mut as_micros as_millis as_mut as_nanos
    as_path as_ptr as_ref as_secs as_secs_f32 as_secs_f64 as_slice as_str binary_search borrow borrow_mut bytes
    canonicalize capacity cast chain char_indices chars checked_add checked_div checked_mul checked_sub chunks
    chunks_exact clamp clone cloned code collect compare_exchange components concat contains contains_key copied
    create_dir create_dir_all current_dir current_exe dedup deref deserialize difference downcast downcast_mut
    downcast_ref downgrade drain duration_since elapsed ends_with entry enumerate env_clear env_remove envs
    eq_ignore_ascii_case expect extension fetch_add fetch_sub file_name file_stem fill filter_map find find_map
    flat_map flatten flush fold for_each from_slice from_str from_utf8 from_utf8_lossy from_value get_mut
    get_or_insert get_or_insert_with hash insert into into_boxed_str into_inner into_iter into_keys into_path_buf
    into_string into_values is_absolute is_alphabetic is_alphanumeric is_ascii is_ascii_digit is_char_boundary
    is_digit is_dir is_empty is_err is_file is_lowercase is_match is_none is_none_or is_ok is_ok_and is_ready
    is_some is_some_and is_symlink is_terminal is_uppercase is_whitespace is_zero iter iter_mut kill last lines
    load local_addr lock map_err map_while matches max_by_key min_by_key mode modified next ok_or ok_or_else
    or_default or_else or_insert or_insert_with output partial_cmp partition peek peekable pop_back pop_front
    position push push_back push_front push_str range read_dir read_line read_to_end read_to_string recv
    recv_timeout reduce remove remove_dir remove_dir_all remove_file rename retain retain_mut rposition rsplit
    rsplit_once saturating_add saturating_mul saturating_sub serialize set_permissions signal skip skip_while
    sort_by sort_by_key sort_unstable sort_unstable_by spawn splice split_at split_first split_last split_off
    split_once split_whitespace splitn starts_with stderr stdin stdout step_by store strip_prefix strip_suffix
    strong_count success swap swap_remove symlink_metadata sync_all take take_while to_ascii_lowercase
    to_ascii_uppercase to_bytes to_digit to_lowercase to_owned to_path_buf to_socket_addrs to_str to_string
    to_string_lossy to_string_pretty to_uppercase to_value to_vec transpose trim trim_end trim_end_matches
    trim_matches trim_start trim_start_matches truncate try_borrow try_fold try_for_each try_from try_into try_lock
    try_recv try_wait unlock unwrap unwrap_err unwrap_or unwrap_or_default unwrap_or_else unzip upgrade value
    values_mut wait wait_with_output windows with_extension wrapping_add wrapping_mul wrapping_sub write_all
    write_fmt write_str
";

/// The built-in types, files and paths, `re`, `datetime`, `logging`, `asyncio`,
/// `unittest`, sockets and database cursors, the response of an HTTP client, and
/// the methods every `pydantic` model has.
const PYTHON: &str = "
    acquire add_argument add_parser add_subparsers as_posix assertEqual assertIn assertIsNone assertRaises
    assertTrue astimezone bind cancel cancelled capitalize casefold chdir chmod choice clear commit communicate
    copyfile copytree create_subprocess_exec create_task critical cursor debug delenv difference digest discard
    done dumps environ error exception executemany executescript exists expanduser fetchall fetchmany fetchone
    fileno find findall finditer flush format_map fromhex fromisoformat fromkeys fullmatch gather get_event_loop
    get_name get_nowait getcwd getenv getLogger getvalue glob group groupdict groups hexdigest info insert
    intersection is_alive is_dir is_file is_relative_to is_set is_symlink isalnum isalpha isatty isdigit isinstance
    isoformat isspace issubset issuperset iterdir joinpath kill ljust loads lstrip makedirs match mean mkdir
    mkdtemp mkstemp model_copy model_dump model_dump_json model_json_schema model_validate model_validate_json
    monotonic most_common parse_args partition perf_counter poll Popen popitem popleft print_help put_nowait qsize
    raise_for_status read_bytes read_text readline readlines relative_to remove removeprefix removesuffix rename
    resolve result reverse rfind rglob rjust rmtree rollback rpartition rsplit rstrip sample seek set_defaults
    setattr setdefault setenv setitem sha256 shutdown sleep splitlines strftime strptime symlink_to terminate throw
    time timestamp title total_seconds touch translate union unlink urlopen wait wait_for warn warning with_suffix
    write_bytes write_text writelines zfill
";

/// TypeScript and JavaScript: the built-in objects, the DOM and the console.
const SCRIPT: &str = "
    abort addEventListener appendChild apply assign bind call catch charAt charCodeAt clear clone concat
    createElement debug delete disconnect dispatchEvent endsWith entries error every exec fill finally find
    findIndex findLast flat flatMap focus forEach freeze fromEntries getAttribute getElementById getItem getTime
    hasOwnProperty includes indexOf info isArray isInteger kill lastIndexOf localeCompare match matchAll padEnd
    padStart parse pipe preventDefault push querySelector querySelectorAll race reduce reject removeEventListener
    removeItem repeat replaceAll resolve reverse scrollIntoView setAttribute setItem shift slice some splice
    startsWith stopPropagation stringify subarray substring test text then toFixed toISOString toLocaleString
    toLowerCase toString toUpperCase trim trimEnd trimStart unshift valueOf warn writeText
";

/// `error`, `Stringer`, and the methods of `io`, `sync`, `time` and `testing`.
const GO: &str = "
    Close Decode Done Encode Error Errorf Fatal Fatalf Format Fprintf Fprintln Helper Join Lock Marshal Printf
    Println Read ReadAll RLock RUnlock Scan Split Sprint Sprintf String Unlock Unmarshal Unwrap Wait Write
    WriteString
";

/// Java, Kotlin, Scala and Groovy: `Object`, strings, collections, `Optional`.
const JVM: &str = "
    addAll charAt clear collect contains containsKey containsValue copyOf entrySet equals equalsIgnoreCase flatMap
    forEach getClass getMessage getOrDefault getOrElse hashCode hasNext indexOf isBlank isEmpty isNotBlank
    isNotEmpty isPresent iterator joinToString keySet length listOf mapOf next orElse orElseThrow parseInt print
    println printStackTrace putAll putIfAbsent remove size stream substring toArray toInt toList toLowerCase
    toString toUpperCase trim valueOf
";

/// `object`, strings, collections and LINQ.
const CSHARP: &str = "
    Append AppendLine Clear Contains ContainsKey Dispose Equals FirstOrDefault Format GetHashCode GetType IndexOf
    Invoke IsNullOrEmpty IsNullOrWhiteSpace Join OrderBy Parse Remove Replace Select SelectMany SingleOrDefault
    Split StartsWith Substring ToArray ToDictionary ToList ToLower ToString ToUpper Trim TryGetValue TryParse Where
    WriteLine
";

/// C++ strings and containers, for every language of its family.
const C: &str = "
    back begin c_str capacity clear data emplace emplace_back empty erase find front insert length lock pop_back
    pop_front push push_back push_front reserve reset resize size substr swap unlock
";

/// `Object`, strings and `Enumerable`.
const RUBY: &str = "
    any? chomp collect compact downcase each each_with_index empty? fetch flatten freeze gsub has_key? include?
    inject is_a? key? length merge nil? present? push reduce reject respond_to? select size to_a to_h to_i to_s
    to_sym uniq upcase
";

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::lang;

    #[test]
    fn short_and_common_names_are_dropped_in_every_language() {
        for lang in [lang::PYTHON, lang::RUST, lang::GO, lang::HASKELL, ""] {
            for name in ["ok", "x"] {
                assert_eq!(dropped_name(lang, name), Some(Dropped::Short), "{lang} {name}");
            }
            for name in ["json", "startswith", "replace", "update", "close"] {
                assert_eq!(dropped_name(lang, name), Some(Dropped::Common), "{lang} {name}");
            }
            for name in ["save", "save_task", "recordDelivery", "render", "search", "execute"] {
                assert_eq!(dropped_name(lang, name), None, "{lang} {name}");
            }
        }
    }

    #[test]
    fn a_standard_name_is_dropped_in_its_own_language_only() {
        for (lang, name) in [
            (lang::RUST, "unwrap"),
            (lang::PYTHON, "setenv"),
            (lang::PYTHON, "__getattribute__"),
            (lang::TYPESCRIPT, "forEach"),
            (lang::JAVASCRIPT, "forEach"),
            (lang::GO, "Error"),
            (lang::KOTLIN, "hashCode"),
            (lang::CSHARP, "ToString"),
            (lang::CPP, "push_back"),
            (lang::RUBY, "each"),
        ] {
            assert_eq!(dropped_name(lang, name), Some(Dropped::Standard), "{lang} {name}");
            assert_eq!(dropped_name(lang::ELIXIR, name), None, "{name}");
        }
        assert_eq!(dropped_name(lang::PYTHON, "unwrap"), None);
    }

    #[test]
    fn the_common_names_are_the_original_ones_and_no_list_repeats_them() {
        assert_eq!(NAMES[""].len(), 37);
        for (family, names) in NAMES.iter().filter(|(family, _)| !family.is_empty()) {
            assert!(names.iter().all(|n| n.len() >= 4), "{family}");
            assert!(names.is_disjoint(&NAMES[""]), "{family}");
        }
    }
}
