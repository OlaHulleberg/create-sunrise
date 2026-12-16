//! `/create debuginfo`: the report Create copies for a GitHub issue (`DebugInformation` and
//! `ServerDebugInfoPacket.printInfo`). A report is sections of `name: value` lines; the client
//! puts its own report above the server's from the reply.

/// The most bytes of one side's report: about a thousand mods. Both sides' fit in the 65,535 bytes
/// of one string of a chat line.
const MAX_REPORT: usize = 30_000;

/// The lines a chat line shows of the text it copies: they fit the 240 pixels a window has at least.
const PREVIEW_LINES: usize = 20;
const PREVIEW_WIDTH: usize = 100;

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
    /// Markdown for a GitHub issue. Past `MAX_REPORT` bytes the last lines are left out, with how many.
    pub fn render(&self, side: &str) -> String {
        let whole = self.render_all(side);
        if whole.len() <= MAX_REPORT {
            return whole;
        }
        let mut cut = self.clone();
        let mut over = whole.len() + 100 - MAX_REPORT;
        let mut left_out = 0;
        while over > 0
            && let Some(entry) = cut.sections.iter_mut().rev().find_map(|s| s.entries.pop())
        {
            over = over.saturating_sub(entry.name.len() + entry.value.len() + 4);
            left_out += 1;
        }
        cut.put("Lines left out", left_out.to_string());
        cut.render_all(side)
    }

    fn render_all(&self, side: &str) -> String {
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

/// `ServerDebugInfoPacket.handle`: the client's report, then the server's below it; none for a
/// server's that is over what one sends.
pub fn client_and_server(client: &Report, server: &str) -> Option<String> {
    if server.len() > MAX_REPORT {
        return None;
    }
    let mut out = client.render("Client");
    out.push_str("\n\n");
    out.push_str(server);
    Some(out)
}

/// The first lines of `text`, each cut short, for the player to see what a click copies.
pub fn preview(text: &str) -> String {
    let mut lines = text.lines();
    let mut out: Vec<String> = lines
        .by_ref()
        .take(PREVIEW_LINES)
        .map(|l| l.replace('\t', "  ").chars().take(PREVIEW_WIDTH).collect())
        .collect();
    if lines.next().is_some() {
        out.push("...".to_owned());
    }
    out.join("\n")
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
            Some(format!("{}\n\n{}", client.render("Client"), server))
        );
    }

    #[test]
    fn a_report_of_too_many_mods_is_cut_to_what_a_client_takes() {
        let mods: Vec<(String, String)> = (0..5000)
            .map(|i| (format!("mod{i}"), format!("A mod's name {i}")))
            .collect();
        let mut report = report();
        report.other_mods(mods.iter().map(|(i, n)| (i.as_str(), n.as_str(), "1.0.0")));
        let server = report.render("Server");
        assert!((MAX_REPORT - 200..=MAX_REPORT).contains(&server.len()));
        assert!(server.contains("\tA mod's name 0: 1.0.0\n"));
        let shown = server.matches("A mod's name").count();
        assert!(server.ends_with(&format!(
            "\tLines left out: {}\n```\n\n</details>\n",
            5000 - shown
        )));
        let both = client_and_server(&report, &server).expect("a server's own report is taken");
        assert!(both.len() <= usize::from(u16::MAX));
        assert_eq!(
            client_and_server(&report, &"a".repeat(MAX_REPORT + 1)),
            None
        );
    }

    #[test]
    fn a_preview_is_a_few_short_lines() {
        assert_eq!(preview("a\n\tb"), "a\n  b");
        let long = format!("{}\n", "x".repeat(5000)).repeat(5000);
        let shown = preview(&long);
        assert_eq!(shown.lines().count(), PREVIEW_LINES + 1);
        assert!(shown.lines().all(|l| l.len() <= PREVIEW_WIDTH) && shown.ends_with("\n..."));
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
