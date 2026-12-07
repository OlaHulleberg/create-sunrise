//! The one place the glue reaches the mod API.
//!
//! On Sunrise this is a plain re-export of `mod_api`. The rest of the glue and `create::api` name
//! the API as `crate::platform::...` and never `mod_api::...`; a test below keeps it that way.
//!
//! `#[sunrise_mod]` and `#[sunrise_part]` expand to `mod_api::...` paths of their own, so the
//! `sunrise-mod-api` dependency stays under its library name `mod_api`.

pub use mod_api::*;

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }

    #[test]
    fn the_glue_reaches_the_mod_api_only_through_platform() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = vec![src.join("lib.rs")];
        rust_files(&src.join("api"), &mut files);
        rust_files(&src.join("glue"), &mut files);
        rust_files(&src.join("test_support"), &mut files);
        let strays: Vec<_> = files
            .iter()
            .filter(|file| {
                // The host-area macros are named `__mod_api_impl_*`.
                let text = std::fs::read_to_string(file).unwrap();
                text.replace("__mod_api_impl_", "").contains("mod_api")
            })
            .collect();
        assert!(
            strays.is_empty(),
            "name the mod API through crate::platform, not mod_api: {strays:?}"
        );
    }
}
