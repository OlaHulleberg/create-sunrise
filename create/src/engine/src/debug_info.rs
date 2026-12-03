//! `/create debuginfo`'s report (`DebugInformation`, `ServerDebugInfoPacket.printInfo`,
//! `DebugInfoSection.print`, `InfoEntry.print`): sections of named values, printed as the
//! `<details>` block a GitHub issue takes.

/// One `InfoEntry`: a name and its value.
pub struct Entry {
    pub name: String,
    pub value: String,
}

/// One `DebugInfoSection`.
pub struct Section {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// What each side knows of itself. Create's `Ponder Version`, `NeoForge Version`, `Mod Git
/// Commit`, its `Graphics` section and `System Information`'s Java, JVM, memory, CPU and graphics
/// card entries have nothing to read here (no Ponder, NeoForge or JVM, no build commit, and no
/// graphics or CPU query in the API), so they are left out.
pub struct Environment<'a> {
    pub mod_version: &'a str,
    pub game_version: &'a str,
    pub sunrise_version: &'a str,
    pub operating_system: &'a str,
    /// `listAllOtherMods`: each other loaded mod's display name and version.
    pub other_mods: &'a [(String, String)],
}

/// The sections `DebugInformation` registers for both sides.
pub fn sections(env: &Environment) -> Vec<Section> {
    let entry = |name: &str, value: &str| Entry {
        name: name.to_owned(),
        value: value.to_owned(),
    };
    vec![
        Section {
            name: "Create".to_owned(),
            entries: vec![
                entry("Mod Version", env.mod_version),
                entry("Minecraft Version", env.game_version),
                entry("Sunrise Version", env.sunrise_version),
            ],
        },
        Section {
            name: "System Information".to_owned(),
            entries: vec![entry("Operating System", env.operating_system)],
        },
        Section {
            name: "Other Mods".to_owned(),
            entries: env
                .other_mods
                .iter()
                .map(|(name, version)| entry(name, version))
                .collect(),
        },
    ]
}

/// `ServerDebugInfoPacket.printInfo`: `sections` of `side` as a collapsible block.
pub fn print(side: &str, sections: &[Section]) -> String {
    let mut out = format!("<details>\n<summary>{side} Info</summary>\n\n```\n");
    for (i, section) in sections.iter().enumerate() {
        if i != 0 {
            out.push('\n');
        }
        out.push_str(&section.name);
        out.push_str(":\n");
        for entry in &section.entries {
            print_entry(&mut out, entry);
        }
    }
    out.push_str("```\n\n</details>\n");
    out
}

/// `InfoEntry.print` one level down: a value of several lines continues under its first, aligned
/// after `name: `. `String.split` drops trailing empty lines.
fn print_entry(out: &mut String, entry: &Entry) {
    out.push('\t');
    if !entry.value.contains('\n') {
        out.push_str(&format!("{}: {}\n", entry.name, entry.value));
        return;
    }
    let mut lines: Vec<&str> = entry.value.split('\n').collect();
    while lines.last() == Some(&"") {
        lines.pop();
    }
    let start = format!("{}: ", entry.name);
    let extra = " ".repeat(start.encode_utf16().count());
    let mut lines = lines.into_iter();
    out.push_str(&format!("{start}{}\n", lines.next().unwrap_or("")));
    for line in lines {
        out.push_str(&format!("\t{extra}{line}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_a_details_block_of_sections() {
        let mods = [("Some Mod".to_owned(), "1.2".to_owned())];
        let env = Environment {
            mod_version: "6.0.11-0.1.0",
            game_version: "26.3",
            sunrise_version: "dev",
            operating_system: "linux (x86_64)",
            other_mods: &mods,
        };
        assert_eq!(
            print("Server", &sections(&env)),
            "<details>\n<summary>Server Info</summary>\n\n```\n\
             Create:\n\tMod Version: 6.0.11-0.1.0\n\tMinecraft Version: 26.3\n\tSunrise Version: dev\n\
             \nSystem Information:\n\tOperating System: linux (x86_64)\n\
             \nOther Mods:\n\tSome Mod: 1.2\n\
             ```\n\n</details>\n"
        );
    }

    #[test]
    fn a_value_of_several_lines_continues_aligned_under_its_first() {
        let section = Section {
            name: "S".to_owned(),
            entries: vec![Entry {
                name: "Key".to_owned(),
                value: "a\nb\nc\n\n".to_owned(),
            }],
        };
        assert_eq!(
            print("Client", &[section]),
            "<details>\n<summary>Client Info</summary>\n\n```\nS:\n\tKey: a\n\t     b\n\t     c\n```\n\n</details>\n"
        );
    }
}
