//! The name of the component that a file is.

/// Parts of the name of a file that say where it is shown, and are not of the component:
/// `Chart.client.vue` of Nuxt.
const MARKS: [&str; 3] = [".client", ".global", ".server"];

/// `OrderCard` for `components/OrderCard.vue`, `components/order-card.vue` and
/// `components/order-card/index.vue`. A page keeps the signs that its framework gives it:
/// `+page` for `routes/+page@.svelte`, `[id]` for `pages/[...id].vue`.
pub(crate) fn component_name(path: &str) -> String {
    let mut parts = path.rsplit('/');
    let file = parts.next().unwrap_or(path);
    let mut stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    while let Some(plain) = MARKS.iter().find_map(|mark| stem.strip_suffix(mark)) {
        stem = plain;
    }
    // What stands behind the `@` is the layout that a page of SvelteKit takes.
    if stem.starts_with('+') {
        stem = stem.split('@').next().unwrap_or(stem);
    }
    if stem == "index" {
        stem = parts.next().unwrap_or(stem);
    }
    // `pages/[...slug].astro`
    pascal_case(&stem.replace("...", ""))
}

/// `order-card`, `order_card` and `orderCard` as `OrderCard`. A dot is no part of a name,
/// because the names of the graph are put together with them.
pub(crate) fn pascal_case(written: &str) -> String {
    let words = written.split(['-', '_', '.', ' ']).filter(|word| !word.is_empty());
    let with_capital = |word: &str| -> String {
        let mut letters = word.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        first.chain(letters).collect()
    };
    words.map(with_capital).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_component_is_called_like_its_file_or_its_folder() {
        for (path, name) in [
            ("src/components/OrderCard.vue", "OrderCard"),
            ("src/components/order-card.vue", "OrderCard"),
            ("src/components/order_card/index.vue", "OrderCard"),
            ("src/lib/button.svelte", "Button"),
            ("components/Chart.client.vue", "Chart"),
            ("Button.stories.svelte", "ButtonStories"),
            ("index.vue", "Index"),
            ("src/routes/notes/+page.svelte", "+page"),
            ("src/routes/+page@.svelte", "+page"),
            ("src/routes/+layout@(app).svelte", "+layout"),
            ("pages/orders/[id].vue", "[id]"),
            ("pages/[...slug].astro", "[slug]"),
            ("pages/404.astro", "404"),
        ] {
            assert_eq!(component_name(path), name, "{path}");
        }
    }
}
