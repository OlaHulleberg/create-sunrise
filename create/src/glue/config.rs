//! Create's settings (`AllConfigs`): `create-server.toml`, a server's rules for one world, and
//! `create-client.toml`, a player's own choices (`create_engine::config`). The game reads both
//! files and tells of a change while it runs. A server tells its rules to each client as it joins
//! and as they change; a client goes by those, never by a server file of its own.

use super::subsystem::Subsystem;
use super::{net, world};
use crate::platform::{
    ClientHost, ConfigEvent, ConfigKind, ConfigSnapshot, ConfigSpec, HostSide, PlayerRef,
    Registrar, RegistrationContext, ServerHost,
};
use create_engine::config::{Client, Server, Settings, Trouble};
use std::cell::RefCell;
use std::sync::{Arc, LazyLock};

const CHANNEL: &str = "create:config";

thread_local! {
    /// The rules of the server on this thread, while it has a world.
    static RULES: RefCell<Option<Arc<Server>>> = RefCell::default();
    /// The rules of the server the client on this thread plays on.
    static TOLD: RefCell<Arc<Server>> = RefCell::default();
    /// The choices of the player of the client on this thread.
    static CHOICES: RefCell<Arc<Client>> = RefCell::default();
}

static CREATES: LazyLock<Arc<Server>> = LazyLock::new(Arc::default);

/// The rules of the world this server runs.
pub fn rules() -> Arc<Server> {
    RULES.with_borrow(|r| r.as_ref().unwrap_or(&CREATES).clone())
}

/// Where a call doesn't say whether a server or a client makes it: the rules of whichever it is.
pub fn in_force() -> Arc<Server> {
    RULES.with_borrow(Option::clone).unwrap_or_else(told)
}

/// On a client: the rules of the server it plays on, Create's defaults until it was told.
pub fn told() -> Arc<Server> {
    TOLD.with_borrow(Arc::clone)
}

/// The choices of this client's player.
pub fn client() -> Arc<Client> {
    CHOICES.with_borrow(Arc::clone)
}

pub struct Config;

impl Subsystem for Config {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        register::<Server>(r, ConfigKind::Server, server_file);
        register::<Client>(r, ConfigKind::Client, |_, new| {
            CHOICES.with_borrow_mut(|c| *c = Arc::new(new));
        });
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        tell(host, &[player]);
    }

    fn server_message(&self, _host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != CHANNEL {
            return false;
        }
        if let Ok(text) = std::str::from_utf8(data) {
            TOLD.with_borrow_mut(|t| *t = Arc::new(Server::read(text).0));
        }
        true
    }

    fn client_logging_out(&self) {
        TOLD.with_borrow_mut(|t| *t = Arc::default());
    }
}

/// The server's file was read, has changed (its players hear of it), or closes with its world.
fn server_file(event: ConfigEvent<'_>, new: Server) {
    match event {
        ConfigEvent::Unloading(_) => RULES.with_borrow_mut(|r| *r = None),
        ConfigEvent::Reloading(HostSide::Server(host)) => {
            set_rules(new);
            let players = host.players().server_players();
            tell(host, &players);
        }
        _ => set_rules(new),
    }
}

/// `new` are the rules from now on, also of the world if one is open.
pub(in crate::glue) fn set_rules(new: Server) {
    let new = Arc::new(new);
    RULES.with_borrow_mut(|r| *r = Some(new.clone()));
    world::with_world(|w| w.configure(new));
}

/// `players` learn the rules: all that differs from Create's defaults, so a client told before
/// keeps none of the old ones.
fn tell(host: &mut dyn ServerHost, players: &[PlayerRef]) {
    let text = rules().changes();
    net::send_latest_to_players(host, players, CHANNEL, &[], text.as_bytes());
}

fn register<S: Settings + 'static>(
    r: &mut dyn Registrar,
    kind: ConfigKind,
    then: fn(ConfigEvent<'_>, S),
) {
    let spec = ConfigSpec::new(kind, S::default().file());
    let listener = move |event: ConfigEvent<'_>, file: &ConfigSnapshot| {
        let (settings, trouble) = S::read(&file.text);
        if !matches!(event, ConfigEvent::Unloading(_)) {
            for t in trouble {
                log::warn!("[create] {}: {}", file.path.display(), say(&t));
            }
        }
        then(event, settings);
        Ok(())
    };
    if let Err(e) = r.register_config(spec, Some(Arc::new(listener))) {
        log::error!("[create] {e}; Create's defaults are used");
    }
}

fn say(t: &Trouble) -> String {
    match t {
        Trouble::Line(n) => format!("line {n} can't be read and is left out"),
        Trouble::Clamped(name) => format!("{name} is out of its range; the nearest value is used"),
        Trouble::Refused(name) => {
            format!("{name} has a value of the wrong kind; the default is used")
        }
        Trouble::Unknown(name) => format!("{name} is no setting this port has"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    const PLAYER: u128 = 7;

    /// What the server told since the last call, as the rules a client that hears it goes by.
    fn heard(s: &mut TestServer) -> Vec<(u128, Server)> {
        let sent = std::mem::take(&mut s.sent).into_iter();
        let rules = sent.filter(|(_, channel, _)| channel == CHANNEL);
        rules
            .map(|(to, _, data)| (to, Server::read(std::str::from_utf8(&data).unwrap()).0))
            .collect()
    }

    fn short_belts() -> Server {
        Server {
            max_belt_length: 7,
            disable_stress: true,
            ..Server::default()
        }
    }

    #[test]
    fn a_world_s_rules_go_with_it_and_its_players_hear_them() {
        let test = "glue::config::tests::a_world_s_rules_go_with_it_and_its_players_hear_them";
        isolated_assembly(test, || {
            let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
            s.join(PLAYER);
            world::with_test_world(world, || {
                let player = crate::glue::player_of(&s, PLAYER).unwrap();
                assert_eq!(*rules(), Server::default());
                set_rules(short_belts());
                assert_eq!(*rules(), short_belts());
                assert_eq!(world::with_world(|w| w.config().max_belt_length), Some(7));
                Config.player_joined(&mut s, player);
                assert_eq!(heard(&mut s), [(PLAYER, short_belts())]);

                // Changed while they play: they hear it at once, back at Create's too.
                server_file(
                    ConfigEvent::Reloading(HostSide::Server(&mut s)),
                    Server::default(),
                );
                assert_eq!(heard(&mut s), [(PLAYER, Server::default())]);
                assert_eq!(world::with_world(|w| w.config().max_belt_length), Some(20));

                set_rules(short_belts());
                server_file(ConfigEvent::Unloading(&mut s), short_belts());
                assert_eq!(
                    *rules(),
                    Server::default(),
                    "nothing is left for the next world"
                );
            });
        });
    }

    #[test]
    fn a_client_goes_by_what_its_server_says_until_it_leaves() {
        let test = "glue::config::tests::a_client_goes_by_what_its_server_says_until_it_leaves";
        isolated_assembly(test, || {
            let mut server = TestServer::with_states(&[]);
            server.join(PLAYER);
            let mut client = TestClient {
                player: crate::glue::player_of(&server, PLAYER).unwrap(),
                server,
                head: None,
                main_hand: None,
                target: None,
            };
            let mut hear =
                |text: &str| Config.server_message(&mut client, CHANNEL, text.as_bytes());
            assert!(hear(&short_belts().changes()));
            assert_eq!(*told(), short_belts());
            assert_eq!(*in_force(), short_belts());
            assert_eq!(
                *rules(),
                Server::default(),
                "a client's thread has no rules of its own"
            );
            // A server at Create's defaults says so, whatever the client heard before.
            assert!(hear(""));
            assert_eq!(*told(), Server::default());
            hear(&short_belts().changes());
            Config.client_logging_out();
            assert_eq!(*told(), Server::default());
        });
    }
}
