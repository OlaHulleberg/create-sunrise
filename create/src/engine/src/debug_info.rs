//! `/create debuginfo`: the report Create copies for a GitHub issue (`DebugInformation` and
//! `ServerDebugInfoPacket.printInfo`). A report is sections of `name: value` lines; the client
//! puts its own report above the server's from the reply.

/// The reply's channel: the server's report text to the player who asked.
pub const CHANNEL: &str = "create:debuginfo";

/// One line of a section (`InfoEntry`).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub value: String,
}

/// A named group of lines (`DebugInfoSection`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub name: String,
    pub entries: Vec<Entry>,
}

/// One side's sections (`DebugInformation.getClientInfo` / `getServerInfo`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub sections: Vec<Section>,
}

impl Report {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts section `name`; `put` and `other_mods` add to the last one started.
    pub fn section(&mut self, name: &str) {
        self.sections.push(Section {
            name: name.to_owned(),
            entries: Vec::new(),
        });
    }

    /// `DebugInfoSection.Builder.put`: one `name: value` line.
    pub fn put(&mut self, name: &str, value: impl Into<String>) {
        if let Some(section) = self.sections.last_mut() {
            section.entries.push(Entry {
                name: name.to_owned(),
                value: value.into(),
            });
        }
    }

    /// `DebugInformation.listAllOtherMods`: every package but Create's own, in the order the
    /// game lists them, by display name and version.
    pub fn other_mods<'a>(&mut self, mods: impl IntoIterator<Item = (&'a str, &'a str, &'a str)>) {
        self.section("Other Mods");
        for (id, name, version) in mods {
            if id == "create" {
                continue;
            }
            self.put(name, version);
        }
    }

    /// `ServerDebugInfoPacket.printInfo`: one `<details>` block of the side's sections, in
    /// Markdown for a GitHub issue.
    pub fn render(&self, side: &str) -> String {
        let mut out = String::from("<details>\n<summary>");
        out.push_str(side);
        out.push_str(" Info</summary>\n\n```\n");
        for (i, section) in self.sections.iter().enumerate() {
            if i != 0 {
                out.push('\n');
            }
            out.push_str(&section.name);
            out.push_str(":\n");
            for entry in &section.entries {
                out.push('\t');
                out.push_str(&entry.name);
                out.push_str(": ");
                out.push_str(&entry.value);
                out.push('\n');
            }
        }
        out.push_str("```\n\n</details>\n");
        out
    }
}

/// `ServerDebugInfoPacket.handle`: the client's report, then the server's below it.
pub fn client_and_server(client: &Report, server: &str) -> String {
    let mut out = client.render("Client");
    out.push_str("\n\n");
    out.push_str(server);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        let mut report = Report::new();
        report.section("Create");
        report.put("Mod Version", "6.0.11-0.1.0");
        report.put("Minecraft Version", "26.3");
        report.other_mods([
            ("create", "Create", "6.0.11-0.1.0"),
            ("geckolib", "GeckoLib", "5.0.0"),
        ]);
        report
    }

    #[test]
    fn a_report_is_create_issue_markdown() {
        assert_eq!(
            report().render("Server"),
            "<details>\n\
             <summary>Server Info</summary>\n\
             \n\
             ```\n\
             Create:\n\
             \tMod Version: 6.0.11-0.1.0\n\
             \tMinecraft Version: 26.3\n\
             \n\
             Other Mods:\n\
             \tGeckoLib: 5.0.0\n\
             ```\n\
             \n\
             </details>\n"
        );
    }

    #[test]
    fn other_mods_leaves_create_out_and_keeps_the_game_order() {
        let mut report = Report::new();
        report.other_mods([
            ("create", "Create", "6.0.11-0.1.0"),
            ("geckolib", "GeckoLib", "5.0.0"),
            ("jei", "Just Enough Items", "26.3.0"),
        ]);
        assert_eq!(report.sections.len(), 1);
        assert_eq!(report.sections[0].name, "Other Mods");
        assert_eq!(
            report.sections[0]
                .entries
                .iter()
                .map(|e| (e.name.as_str(), e.value.as_str()))
                .collect::<Vec<_>>(),
            [("GeckoLib", "5.0.0"), ("Just Enough Items", "26.3.0")]
        );
    }

    #[test]
    fn the_client_report_stands_above_the_server_one() {
        let client = report();
        let server = client.render("Server");
        assert_eq!(
            client_and_server(&client, &server),
            format!("{}\n\n{}", client.render("Client"), server)
        );
    }

    #[test]
    fn a_section_with_no_lines_still_prints_its_heading() {
        let mut report = Report::new();
        report.section("Other Mods");
        assert_eq!(
            report.render("Client"),
            "<details>\n\
             <summary>Client Info</summary>\n\
             \n\
             ```\n\
             Other Mods:\n\
             ```\n\
             \n\
             </details>\n"
        );
    }
}
