//! The recipe serializers machines leave alone (the tag `create:automation_ignore`), which clients
//! are told of: a factory gauge's screen looks for recipes there.
//!
//! The game reads no tags of recipe serializers for a mod (`Tags::registry_tag` answers
//! `Unavailable`), so the tag's files are read here.

use crate::glue::server::ServerLevel;
use crate::platform::prelude::ResourcesHost;
use crate::platform::serde_json::{Value, from_slice};
use crate::platform::{Identifier, PackType, PlayerRef, ServerHost};
use std::cell::RefCell;
use std::collections::HashSet;

const TAG: &str = "create:automation_ignore";

/// The channel that tells clients the ignored serializers: their ids, a line each.
pub(super) const CHANNEL: &str = "create:automation_ignore";

thread_local! {
    /// The levels whose players know the tag last read.
    static TOLD: RefCell<HashSet<usize>> = RefCell::new(HashSet::new());
    /// The client's copy.
    static CLIENT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The members of the tag in the selected data packs.
pub(super) fn ignored(host: &(impl ResourcesHost + ?Sized)) -> Vec<String> {
    let mut found = Vec::new();
    members(host, TAG, &mut HashSet::new(), &mut found);
    found
}

/// `TagLoader`: each pack's file adds to those below it, or replaces them.
fn members(
    host: &(impl ResourcesHost + ?Sized),
    tag: &str,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if !seen.insert(tag.to_owned()) {
        return;
    }
    let (space, path) = tag.split_once(':').unwrap_or(("minecraft", tag));
    let file = format!("{space}:tags/recipe_serializer/{path}.json");
    let Ok(file) = Identifier::parse(&file) else {
        return;
    };
    let mut entries: Vec<String> = Vec::new();
    for copy in host.resource_stack(PackType::ServerData, &file) {
        let Ok(json) = from_slice::<Value>(&copy) else {
            continue;
        };
        if json["replace"] == Value::Bool(true) {
            entries.clear();
        }
        let values = json["values"].as_array().into_iter().flatten();
        let ids = values.filter_map(|v| v.as_str().or_else(|| v["id"].as_str()));
        entries.extend(ids.map(str::to_owned));
    }
    for entry in entries {
        match entry.strip_prefix('#') {
            Some(tag) => members(host, tag, seen, out),
            None if entry.contains(':') => out.push(entry),
            None => out.push(format!("minecraft:{entry}")),
        }
    }
}

/// The tag was read again, or the world closed.
pub(super) fn forget_told() {
    TOLD.with_borrow_mut(HashSet::clear);
}

/// Tells the level's players of the tag read since its last tick.
pub(super) fn tell_level(lv: &mut ServerLevel<'_>) {
    if TOLD.with_borrow_mut(|t| t.insert(lv.dim)) {
        let players = lv.players();
        tell(lv.host, &players);
    }
}

pub(super) fn tell(host: &mut dyn ServerHost, players: &[PlayerRef]) {
    let ignored = super::recipes::with(|r| r.ignored.join("\n")).unwrap_or_default();
    crate::glue::net::send_latest_to_players(host, players, CHANNEL, &[], ignored.as_bytes());
}

pub(super) fn from_server(data: &[u8]) {
    let ignored = String::from_utf8_lossy(data);
    CLIENT.set(ignored.lines().map(str::to_owned).collect());
}

/// The client left the world.
pub(super) fn client_reset() {
    CLIENT.take();
}

/// What the server told this client of.
pub(crate) fn client_ignored() -> Vec<String> {
    CLIENT.with_borrow(Vec::clone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::TestServer;

    #[test]
    fn data_packs_add_to_the_tag_replace_it_and_nest_others() {
        let (mut s, _) = TestServer::with_extra_states(&[], &[], |_| {});
        let tag = |name: &str| format!("{name}.json").replace(':', ":tags/recipe_serializer/");
        assert_eq!(ignored(&s), [""; 0]);
        s.data_files.insert(
            tag(TAG),
            vec![
                br#"{"values":["a:gone"]}"#.to_vec(),
                br#"{"replace":true,"values":["crafting_shaped"]}"#.to_vec(),
                br##"{"values":["#x:more",{"id":"y:odd","required":false}]}"##.to_vec(),
            ],
        );
        let more = format!(r##"{{"values":["x:one","#{TAG}"]}}"##);
        s.data_files.insert(tag("x:more"), vec![more.into_bytes()]);
        let all = ["minecraft:crafting_shaped", "x:one", "y:odd"];
        assert_eq!(ignored(&s), all);
        // A client is told, and forgets it with the world.
        s.join(1);
        super::super::recipes::install_ignored(ignored(&s));
        let player = crate::glue::player_of(&s, 1).unwrap();
        s.sent.clear();
        tell(&mut s, &[player]);
        let (_, channel, data) = s.sent.pop().expect("a message");
        assert_eq!(channel, CHANNEL);
        from_server(&data);
        assert_eq!(client_ignored(), all);
        client_reset();
        assert_eq!(client_ignored(), [""; 0]);
        super::super::recipes::install_empty();
    }
}
