//! What the name of a setting says about its value.

use argus_core::split_words;

/// What a key says about its value, from the least to the most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Says {
    Nothing,
    /// It is about a secret and none itself: `token_url`, `secretName`, `max_tokens`.
    About,
    /// It can be one: `auth`, `iconKey`, `TOKEN_RUNTIME`. Words are shown, what a machine made is not.
    Maybe,
    /// It is one: `password`, `api_key`, `clientSecret`.
    Secret,
}

/// Parts that make a name a secret wherever they stand in it.
const PARTS: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "passcode",
    "secret",
    "credential",
    "apikey",
    "accesskey",
    "privatekey",
    "connectionstring",
    "seedphrase",
    // `redis.conf`
    "requirepass",
    "masterauth",
];
/// Words that do at the end of a name. In front of others they can stand for much else:
/// `TOKEN_OPTIMIZER_PYTHON`.
const LAST: &str = "pwd psw pw dsn salt mnemonic";
/// Words that are used for secrets, and for other things as well: a `pin` can be one of a chip.
const PERHAPS: &str = "auth authorization authentication bearer pepper sas otp pat cookie pass pin";
/// What a `pass` or a `pin` is the password of. In `first_pass` it is none.
const ACCOUNTS: &str =
    "db database user admin root smtp mail email ftp sftp redis postgres pg sql mysql mongo mongodb rabbitmq \
    rabbit amqp mqtt kafka elastic elasticsearch neo4j couchdb influx ldap proxy auth http login key store keystore \
    truststore cert ssl tls sudo become ssh vpn wifi wp app api client server service registry docker git bot bind \
    master";
/// Words in front of `key` that make it one that people think of themselves. Other keys (`stripe_key`)
/// are made by a machine and look like it.
const SECRET_KEYS: &str = "signing sign signature encryption encrypt decryption cipher crypto auth authentication \
    master license licence account service shared session cookie jwt jws hmac aes rsa dsa ssh gpg pgp deploy webhook \
    admin root client app application storage host server tls ssl symmetric security";
/// Words in front of `key` that make it the key of a table, a map or a keyboard.
const PLAIN_KEYS: &str = "primary foreign unique composite candidate natural surrogate business alternate partition \
    sort sorting order range hash clustering distribution dist shard sharding index join group grouping lookup cache \
    object row column field record item entry map dict json config setting property prop metadata label tag annotation \
    topology header query param parameter attribute routing dedupe dedup deduplication idempotency correlation type \
    kind name path public hot shortcut keyboard modifier translation locale feature flag issue ticket parent child \
    arrow enter escape icon restore";
/// First words of a name that asks for a yes or a no: `require_password`.
const FLAGS: &str =
    "allow allowed require requires required has have is use uses using enable enabled disable disabled \
    skip no with without show hide validate check verify needs should can forgot reset";
/// Last words of a name that only tells of a secret: what it is called, where it is, how long it lasts.
const ABOUT: &str = "name names type types kind path paths file files folder dir directory location store storage \
    backend source field fields column columns header headers parameter param in from ref refs reference provider \
    providers manager helper policy method mode style algorithm alg issuer audience scheme strategy format flow grant \
    grants class env environment variable var prefix suffix ttl timeout expiry expires expiration lifetime age length \
    limit limits count max min maximum minimum size days hours minutes seconds ms interval rotation budget usage rate \
    version scope scopes role roles label title description comment note notes message reason error errors event events \
    placeholder hint rule rules pattern regex validator validators hasher hashers strength complexity attempts retries \
    tries status state schema variant variants form input inputs route routes permission permissions";
/// The same of a service that gives or takes the secret: `token_url`. Below `credentials` an address can
/// have the secret in it.
const ADDRESSES: &str = "url urls uri endpoint endpoints host port";
/// Words that make `tokens` those that a model reads and writes: `max_tokens`, `cost_per_token`.
const COUNTED: &str = "max min num total count limit budget usage used per cost price input output prompt completion \
    context window batch chunk reasoning thinking average avg est estimated remaining saved cached chars stop special \
    added keep scope pad eos bos unk mask sep cls";
const COUNTED_ONE: &str = "max min num count limit budget usage used per cost price pad eos bos unk mask sep cls";

/// No name of a setting is longer, and none has more words between blanks. A text can be a key too.
const LONGEST_NAME: usize = 80;
const MOST_BLANKS: usize = 3;

/// The end of a name that is longer than `most`: it is read again for each value that it stands for.
pub(super) fn end_of(name: &str, most: usize) -> &str {
    &name[name.ceil_char_boundary(name.len().saturating_sub(most))..]
}

/// The same with so much of it that it still counts as too long for a name.
fn near(name: &str) -> &str {
    end_of(name, 2 * LONGEST_NAME)
}

pub(super) fn is_one_of(list: &str, word: &str) -> bool {
    list.split(' ').any(|w| w == word)
}

pub(super) fn key(name: &str) -> Says {
    if is_text(name) {
        return Says::Nothing;
    }
    let words = split_words(name);
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return Says::Nothing;
    };
    // The `pw` in the id `GHSA-6pw4` is no word.
    let is_cut_out = |word: &str| {
        let name = name.to_ascii_lowercase();
        let at = name.find(word).unwrap_or(0);
        at > 0 && name.as_bytes()[at - 1].is_ascii_digit()
    };
    let says = match PARTS.iter().any(|part| words.concat().contains(part)) {
        true => Says::Secret,
        false => (0..words.len())
            .filter(|at| !is_cut_out(&words[*at]))
            .map(|at| of_word(&words, at))
            .max()
            .unwrap_or(Says::Nothing),
    };
    if says == Says::Nothing {
        return says;
    }
    if is_one_of(ABOUT, last) || is_one_of(ADDRESSES, last) || counts_tokens(&words) {
        return Says::About;
    }
    match words.len() > 1 && is_one_of(FLAGS, first) {
        true => Says::Maybe,
        false => says,
    }
}

/// Whether a key is a sentence or the path of a file: `"tests/test_password.py": 0.4`.
pub(super) fn is_text(name: &str) -> bool {
    if name.len() > LONGEST_NAME {
        return true;
    }
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    name.matches(' ').count() > MOST_BLANKS
        || name.contains('/') && (1..=4).contains(&ending.len()) && ending.bytes().all(|b| b.is_ascii_lowercase())
}

fn of_word(words: &[String], at: usize) -> Says {
    let word = words[at].as_str();
    let before = at.checked_sub(1).map_or("", |at| words[at].as_str());
    let is_last = at + 1 == words.len();
    match word {
        "key" | "keys" if is_one_of(PLAIN_KEYS, before) => Says::Nothing,
        "key" | "keys" if is_one_of(SECRET_KEYS, before) => Says::Secret,
        "key" | "keys" => Says::Maybe,
        // Where nginx passes a request on to: `fastcgi_pass php:9000`.
        "pass" if is_one_of("fastcgi uwsgi scgi memcached", before) => Says::Nothing,
        "pass" if words.len() == 1 => Says::Secret,
        "pass" | "pin" if is_one_of(ACCOUNTS, before) => Says::Secret,
        // `dbpass`, `rootpw` and `bindpw` of LDAP
        _ if ["pass", "pwd", "pw"]
            .iter()
            .any(|end| word.strip_suffix(end).is_some_and(|who| is_one_of(ACCOUNTS, who))) =>
        {
            Says::Secret
        }
        "tiktoken" => Says::Nothing,
        _ if word.ends_with("token") || word.ends_with("tokens") || is_one_of(LAST, word) => match is_last {
            true => Says::Secret,
            false => Says::Maybe,
        },
        _ if is_one_of(PERHAPS, word) => Says::Maybe,
        _ => Says::Nothing,
    }
}

fn counts_tokens(words: &[String]) -> bool {
    let has = |list: &str| words.iter().any(|w| is_one_of(list, w));
    has("tokens") && has(COUNTED) || has("token") && has(COUNTED_ONE)
}

/// Whether the words of a text are about a secret, wherever they stand: `X-Shop-Token`, `secrets:read`,
/// `The password is wrong`.
pub(super) fn tells_of_secret(text: &str) -> bool {
    let words = split_words(text);
    PARTS.iter().any(|part| words.concat().contains(part))
        || (0..words.len()).any(|at| of_word(&words, at) > Says::Nothing)
}

/// `pass` beside `user` is a password, and beside `fail` it is what went well.
pub(super) fn is_pass(name: &str) -> bool {
    name.eq_ignore_ascii_case("pass")
}

/// Whether the values below this key are parts of a secret: `credentials: { id: ... }`. A `pass` with
/// a list below it is no password.
pub(super) fn has_secrets(name: &str) -> bool {
    key(name) == Says::Secret && !is_pass(name)
}

/// `tokens: { color: { primary: ... } }` is about colours one level further down.
pub(super) fn is_tokens(name: &str) -> bool {
    split_words(near(name)).last().is_some_and(|w| w == "tokens")
}

/// `cache_key`, `restore-keys`: what a thing is found by.
pub(super) fn is_key(name: &str) -> bool {
    split_words(near(name))
        .last()
        .is_some_and(|w| w == "key" || w == "keys")
}

/// Whether a key that says nothing by itself only tells of the secret above it: `type`, `file`.
pub(super) fn is_about(name: &str) -> bool {
    name.starts_with('$') || split_words(near(name)).last().is_some_and(|w| is_one_of(ABOUT, w))
}

/// Whether a key holds what the user reads about the setting above it, in one language or in many.
pub(super) fn is_explanation(name: &str) -> bool {
    is_one_of(
        "label title description comment note message placeholder hint help",
        &near(name).to_ascii_lowercase(),
    )
}

/// The address of a webhook is its key: who has it can call it.
pub(super) fn is_webhook(name: &str) -> bool {
    near(name).to_ascii_lowercase().contains("webhook")
}

/// Whether the keys below this one are names of packages, scripts or features, which say nothing
/// about their values: `"scripts": { "token": "node make-token.js" }`.
pub(super) fn has_names(name: &str) -> bool {
    let name = near(name).to_ascii_lowercase();
    name.ends_with("dependencies")
        || is_one_of(
            "scripts overrides resolutions features extras tasks exports imports bin paths alias aliases",
            &name,
        )
}

/// Whether what stands below this key has a name of its own, which says nothing about the values in it:
/// a job `secret-scan`, a service `vault`, the type `TokenUsage` of a schema.
pub(super) fn has_parts(name: &str) -> bool {
    const PARTS: &str =
        "jobs services stages containers volumes networks properties patternproperties definitions $defs \
        schemas components tables models columns mcpservers servers plugins commands targets workflows";
    is_one_of(PARTS, &near(name).to_ascii_lowercase())
}
