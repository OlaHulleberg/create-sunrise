//! What trains have to say, told in the chat of the players who assembled them
//! (`TrainStatus.tick`).

use crate::glue::world::{level_id, with_world};
use crate::platform::text::TextStyle;
use crate::platform::{ServerHost, Text};
use create_engine::trains::Said;

/// `Train.name`, "Unnamed Train" until it is given one.
pub(in crate::glue) fn train_name(name: &str) -> Text {
    if name.is_empty() {
        Text::translate("create.train.unnamed", Vec::new())
    } else {
        Text::literal(name)
    }
}

fn coloured(text: Text, colour: &str) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(colour.to_owned());
    text.with_style(style)
}

/// Tells each train's owner what waits for them, in whatever level they are; one who is not on the
/// server is told once they are back.
pub(super) fn tell(host: &mut dyn ServerHost) {
    let said = with_world(|w| {
        let mut said = Vec::new();
        for t in &mut w.railway.trains {
            if let Some(owner) = t.train.status.waiting()
                && let Some(player) = host.player(owner)
            {
                said.push((player, t.name.clone(), t.train.status.take()));
            }
        }
        said
    });
    for (player, name, messages) in said.into_iter().flatten() {
        let title = Text::translate("create.train.status", vec![train_name(&name)]);
        let mut lines = vec![coloured(title, "gold")];
        lines.extend(messages.into_iter().flat_map(lines_of));
        for line in lines {
            let _ = player.tell(host, line);
        }
    }
}

/// A message's lines (`displayInformation`, `crash`).
fn lines_of(said: Said) -> Vec<Text> {
    let line = |key: &str, args: Vec<Text>, colour: &str| {
        let words = Text::translate(format!("create.train.status.{key}"), args);
        coloured(Text::literal(" - "), "gray").append(coloured(words, colour))
    };
    let bad = |key: &str, args| line(key, args, "#FFD3B4");
    match said {
        Said::Good(key) => vec![line(key, Vec::new(), "#D5ECC2")],
        Said::Bad(key) => vec![bad(key, Vec::new())],
        Said::About(key, what) => vec![bad(key, vec![Text::literal(what)])],
        Said::Crash(places) => {
            let mut lines = vec![bad("collision", Vec::new())];
            lines.extend(places.into_iter().filter_map(|(dim, [x, y, z])| {
                let at = [level_id(dim)?, format!("{x}, {y}, {z}")];
                Some(bad("collision.where", at.map(Text::literal).to_vec()))
            }));
            lines
        }
    }
}
