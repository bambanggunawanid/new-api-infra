//! The files behind the pages.

/// Name in the address, and the text. The page `index` is `/docs/`.
pub(super) type File = (&'static str, &'static str);

macro_rules! files {
    ($($name:literal),+ $(,)?) => {
        /// The address of a page as a word that lives as long as the program.
        pub(super) fn address(name: &str) -> &'static str {
            match name {
                $($name => concat!("/docs/", $name),)+
                _ => "/docs/",
            }
        }

        /// All pages; their order comes from the heads of the files.
        pub(super) const FILES: &[File] = &[$(($name, include_str!(concat!("../../content/docs/", $name, ".md")))),+];
    };
}

files!(
    "index",
    "quickstart",
    "authentication",
    "sdks",
    "coding-tools",
    "models",
    "chat-completions",
    "messages",
    "responses",
    "embeddings",
    "streaming",
    "errors",
    "limits",
    "billing",
    "command-line",
    "desktop",
    "telegram",
    "account-api",
    "changelog",
    "support",
);

/// The address of a page with the mark of an open question for the owner. Only these can be withheld.
pub(super) fn with_marks() -> impl Iterator<Item = (&'static str, &'static str)> {
    FILES.iter().copied().filter(|(_, text)| crate::texts::is_draft(text))
}

/// Where a page is.
pub(super) fn path(name: &str) -> String {
    if name == "index" { "/docs/".to_owned() } else { format!("/docs/{name}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_of_the_folder_is_a_page() {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/content/docs");
        let mut found: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap().trim_end_matches(".md").to_owned())
            .collect();
        let mut listed: Vec<&str> = FILES.iter().map(|f| f.0).collect();
        found.sort();
        listed.sort_unstable();
        assert_eq!(listed, found);
        assert_eq!((path("index").as_str(), path("limits").as_str()), ("/docs/", "/docs/limits"));
    }
}
