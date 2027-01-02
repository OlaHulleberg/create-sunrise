//! Create's settings (`AllConfigs`): `create-server.toml`, a server's rules for one world, and
//! `create-client.toml`, a player's own choices (`create_engine::config`). The game reads both
//! files and tells of a change while it runs. A server tells its rules to each client as it joins
//! and as they change; a client goes by those, never by a server file of its own. The settings'
//! screen (`settings_screen`) changes them: a player's own at once, a server's by asking it.

use super::subsystem::Subsystem;
use super::{lang, net, settings_screen, world};
use crate::platform::{
    ClientHost, ConfigEvent, ConfigKind, ConfigSnapshot, ConfigSpec, HostSide, PlayerRef,
    Registrar, RegistrationContext, ServerHost, Text,
};
use crate::platform::{
    FeatureError, PlacementModifier, PlacementModifierContext, PlacementModifierDecodeContext,
    PlacementModifierType, RandomSource, Tag,
};
use create_engine::config::{
    Change, Client, Server, Settings, Trouble, read_changes, write_changes,
};
use std::cell::RefCell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

const CHANNEL: &str = "create:config";
/// Client to server: changes a player asks for (`ServerboundConfigPacket`).
const ASK: &str = "create:config_ask";

thread_local! {
    /// The rules of the server on this thread, while it has a world.
    static RULES: RefCell<Option<Arc<Server>>> = RefCell::default();
    /// The rules of the server the client on this thread plays on.
    static TOLD: RefCell<Arc<Server>> = RefCell::default();
    /// The choices of the player of the client on this thread.
    static CHOICES: RefCell<Arc<Client>> = RefCell::default();
    /// The files the server's rules and the player's choices on this thread were read from.
    static SERVER_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static CLIENT_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

static CREATES: LazyLock<Arc<Server>> = LazyLock::new(Arc::default);

/// `disableWorldGen`, for the threads that make chunks.
static NO_WORLD_GEN: AtomicBool = AtomicBool::new(false);

/// `ConfigPlacementFilter`: the step of Create's placed features that asks the setting.
#[derive(Debug)]
struct ConfigFilter;

impl PlacementModifierType for ConfigFilter {
    fn decode(
        &self,
        _: &dyn PlacementModifierDecodeContext,
        _: &Tag,
    ) -> Result<Arc<dyn PlacementModifier>, FeatureError> {
        Ok(Arc::new(Self))
    }
}

impl PlacementModifier for ConfigFilter {
    fn modify(
        &self,
        _: &mut dyn PlacementModifierContext,
        _: &mut dyn RandomSource,
        origin: [i32; 3],
        output: &mut dyn FnMut([i32; 3]) -> Result<(), FeatureError>,
    ) -> Result<(), FeatureError> {
        if NO_WORLD_GEN.load(Ordering::Relaxed) {
            return Ok(());
        }
        output(origin)
    }
}

/// The rules of the world this server runs.
pub fn rules() -> Arc<Server> {
    RULES.with_borrow(|r| r.as_ref().unwrap_or(&CREATES).clone())
}

/// The rules where a client's code runs: those its server told it, Create's defaults until it was
/// told. Code that a server runs as well gets that server's own.
pub fn told() -> Arc<Server> {
    let own = RULES.with_borrow(Option::clone);
    own.unwrap_or_else(|| TOLD.with_borrow(Arc::clone))
}

/// The choices of this client's player.
pub fn client() -> Arc<Client> {
    CHOICES.with_borrow(Arc::clone)
}

/// The file the player's choices are in.
pub fn client_file() -> Option<PathBuf> {
    CLIENT_FILE.with_borrow(Option::clone)
}

pub struct Config;

impl Subsystem for Config {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        r.register_placement_modifier_type("config_filter", ConfigFilter);
        register::<Server>(r, ConfigKind::Server, |event, path, new| {
            SERVER_FILE.with_borrow_mut(|f| *f = Some(path));
            server_file(event, new);
        });
        register::<Client>(r, ConfigKind::Client, |_, path, new| {
            CLIENT_FILE.with_borrow_mut(|f| *f = Some(path));
            CHOICES.with_borrow_mut(|c| *c = Arc::new(new));
        });
    }

    fn player_joined(&self, host: &mut dyn ServerHost, player: PlayerRef) {
        tell(host, &[player]);
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != CHANNEL {
            return false;
        }
        if let Ok(text) = std::str::from_utf8(data) {
            TOLD.with_borrow_mut(|t| *t = Arc::new(Server::read(text).0));
            settings_screen::server_answered(&*host);
        }
        true
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel != ASK {
            return false;
        }
        asked(host, player, data);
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
    NO_WORLD_GEN.store(new.disable_world_gen, Ordering::Relaxed);
    let new = Arc::new(new);
    RULES.with_borrow_mut(|r| *r = Some(new.clone()));
    world::with_world(|w| w.configure(new));
}

/// `ServerboundConfigPacket.handle`: a player asks for changes of the rules. Who may not change
/// them, or asks for what no setting can have, only hears the rules as they are.
fn asked(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let may =
        player.permission_level(&*host).unwrap_or(0) >= 2 || player.is_singleplayer_owner(&*host);
    if may
        && let Some(changes) = read_changes(data)
        && let Ok(new) = rules().changed(&changes)
        && !changes.is_empty()
    {
        let name = player.name(&*host).unwrap_or("a player").to_owned();
        let file = SERVER_FILE.with_borrow(Option::clone);
        match write(file.as_deref(), &new, &changes) {
            Ok(new) => {
                set_rules(new);
                let what = write_changes(&changes).replace('\n', " ");
                log::info!("[create] {name} changed the settings: {what}");
                let players = host.players().server_players();
                return tell(host, &players);
            }
            Err(e) => {
                log::error!("[create] the settings {name} changed can't be saved: {e}");
                let _ = player.tell(host, not_saved(&e));
            }
        }
    }
    tell(host, &[player]);
}

/// Asks the server of the world this client plays in for `changes`.
pub(in crate::glue) fn ask(host: &mut dyn ClientHost, changes: &[Change]) {
    net::send_to_server(host, ASK, write_changes(changes).as_bytes());
}

/// Saves `changes` of this client's own choices, which count at once.
pub(in crate::glue) fn save_client(changes: &[Change]) -> Result<(), Box<Text>> {
    let Ok(new) = client().changed(changes) else {
        return Ok(());
    };
    let file = client_file();
    let new = write(file.as_deref(), &new, changes).map_err(|e| {
        log::error!("[create] the settings can't be saved: {e}");
        Box::new(not_saved(&e))
    })?;
    CHOICES.with_borrow_mut(|c| *c = Arc::new(new));
    Ok(())
}

fn not_saved(e: &io::Error) -> Text {
    Text::translate(lang::SETTINGS_NOT_SAVED, vec![Text::literal(e.to_string())])
}

/// Writes `changes`, which are `new`'s values, into the settings' file, and gives what the file
/// then says. It is the file as it is now, with what its owner wrote since it was read.
fn write<S: Settings>(file: Option<&Path>, new: &S, changes: &[Change]) -> io::Result<S> {
    let file = file.ok_or(io::ErrorKind::NotFound)?;
    // A link stays one.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_owned());
    let (text, old) = match std::fs::read(&file) {
        Ok(bytes) => {
            // Renaming over it would pass by its owner's word that it isn't to be written.
            let old = file.metadata()?.permissions();
            if old.readonly() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let text = String::from_utf8(bytes).map_err(io::Error::other)?;
            (new.write_into(&text, changes), Some(old))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (new.file(), None),
        Err(e) => return Err(e),
    };
    let mut staged = file.clone().into_os_string();
    staged.push(".new");
    let put = || {
        let mut out = std::fs::File::create(&staged)?;
        out.write_all(text.as_bytes())?;
        if let Some(old) = old {
            out.set_permissions(old)?;
        }
        out.sync_all()?;
        std::fs::rename(&staged, &file)
    };
    put().inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })?;
    Ok(S::read(&text).0)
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
    then: fn(ConfigEvent<'_>, PathBuf, S),
) {
    let spec = ConfigSpec::new(kind, S::default().file());
    let listener = move |event: ConfigEvent<'_>, file: &ConfigSnapshot| {
        let (settings, trouble) = S::read(&file.text);
        if !matches!(event, ConfigEvent::Unloading(_)) {
            for t in trouble {
                log::warn!("[create] {}: {}", file.path.display(), say(&t));
            }
        }
        then(event, file.path.to_owned(), settings);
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
                assert_eq!(*told(), short_belts(), "code both sides run asks this one");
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
    fn only_who_may_changes_the_rules_and_the_file_keeps_the_rest() {
        let test =
            "glue::config::tests::only_who_may_changes_the_rules_and_the_file_keeps_the_rest";
        isolated_assembly(test, || {
            const GUEST: u128 = 8;
            let dir = std::env::temp_dir().join(format!("create-ask-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("create-server.toml");
            let written = "# ours\n[kinetics]\nmaxBeltLength = 9 # short\nmine = 1\n";
            std::fs::write(&path, written).unwrap();
            SERVER_FILE.with_borrow_mut(|f| *f = Some(path.clone()));
            let text = || std::fs::read_to_string(&path).unwrap();
            let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
            s.join(PLAYER);
            s.join(GUEST);
            world::with_test_world(world, || {
                set_rules(Server::read(written).0);
                let ask = |s: &mut TestServer, player, asked: &str| {
                    let player = crate::glue::player_of(s, player).unwrap();
                    assert!(Config.client_message(s, player, ASK, asked.as_bytes()));
                    heard(s)
                };
                let now = |length| Server {
                    max_belt_length: length,
                    ..Server::default()
                };
                let longer = "[kinetics]\nmaxBeltLength = 30\n";
                // Level 1 may not: nothing changes, and they hear what the rules are.
                s.levels.insert(GUEST, 1);
                assert_eq!(ask(&mut s, GUEST, longer), [(GUEST, now(9))]);
                assert_eq!((text().as_str(), &*rules()), (written, &now(9)));

                // Level 2 may, and all hear of it.
                s.levels.insert(GUEST, 2);
                let mut told = ask(&mut s, GUEST, longer);
                told.sort_by_key(|(to, _)| *to);
                assert_eq!(told, [(PLAYER, now(30)), (GUEST, now(30))]);
                let kept = written.replace("= 9", "= 30");
                assert_eq!((text(), &*rules()), (kept.clone(), &now(30)));
                assert_eq!(world::with_world(|w| w.config().max_belt_length), Some(30));

                // What no setting can have isn't taken, nor anything beside it.
                for bad in [
                    "[kinetics]\nmaxBeltLength = 4\n",
                    "[kinetics]\nmaxBeltLength = true\n",
                    "[kinetics]\nmaxBeltLength = 40\nnoSuch = 1\n",
                    "[kinetics]\nmaxBeltLength = 40\nmaxRotationSpeed = 5\n",
                    "[kinetics",
                    "",
                ] {
                    assert_eq!(ask(&mut s, GUEST, bad), [(GUEST, now(30))], "{bad}");
                }
                let long = format!("{longer}#{}", "x".repeat(1 << 16));
                assert_eq!(ask(&mut s, GUEST, &long), [(GUEST, now(30))]);
                assert_eq!((text(), &*rules()), (kept, &now(30)));

                // Whose world it is may, with or without cheats.
                s.owner = Some(PLAYER);
                ask(&mut s, PLAYER, "[kinetics]\nmaxBeltLength = 12\n");
                assert_eq!(*rules(), now(12));

                // A file its owner made read-only stays as it is, and the player hears why.
                let writable = std::fs::metadata(&path).unwrap().permissions();
                let mut locked = writable.clone();
                locked.set_readonly(true);
                let before = text();
                std::fs::set_permissions(&path, locked).unwrap();
                ask(&mut s, PLAYER, longer);
                assert_eq!((text(), &*rules()), (before, &now(12)));
                assert_eq!(s.told.len(), 1);
                assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
                std::fs::set_permissions(&path, writable).unwrap();

                // One that can't be written: the same.
                std::fs::remove_dir_all(&dir).unwrap();
                ask(&mut s, PLAYER, longer);
                assert_eq!(*rules(), now(12));
                assert_eq!(s.told.len(), 2);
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

    #[test]
    fn the_items_in_filter_slots_are_drawn_as_near_as_the_player_chose() {
        let test =
            "glue::config::tests::the_items_in_filter_slots_are_drawn_as_near_as_the_player_chose";
        isolated_assembly(test, || {
            let mut server = TestServer::with_states(&[]);
            server.join(PLAYER);
            server.standing = vec![(PLAYER, [0.5, 64.5, 0.5])];
            let client = TestClient {
                player: crate::glue::player_of(&server, PLAYER).unwrap(),
                server,
                head: None,
                main_hand: None,
                target: None,
            };
            let seen = || [10, 11, 20, 21].map(|x| crate::glue::slots_near(&client, [x, 64, 0]));
            assert_eq!(seen(), [true, false, false, false]);
            CHOICES.set(Arc::new(Client {
                filter_item_render_distance: 20.0,
                ..Client::default()
            }));
            assert_eq!(seen(), [true, true, true, false]);
        });
    }

    /// A modifier asked where nothing is known of the world.
    struct Nowhere;

    impl PlacementModifierContext for Nowhere {
        fn metadata(&self) -> &dyn crate::platform::BlockMetadata {
            unreachable!()
        }
        fn state(&self, _: crate::platform::BlockKey) -> crate::platform::BlockState {
            unreachable!()
        }
        fn state_with(
            &self,
            _: crate::platform::BlockKey,
            _: &[(&str, &str)],
        ) -> crate::platform::BlockState {
            unreachable!()
        }
        fn is_air(&self, _: crate::platform::BlockState) -> bool {
            unreachable!()
        }
        fn world_seed(&mut self) -> Option<i64> {
            None
        }
        fn min_y(&mut self) -> Option<i32> {
            None
        }
        fn max_y(&mut self) -> Option<i32> {
            None
        }
        fn sea_level(&mut self) -> Option<i32> {
            None
        }
        fn block(&mut self, _: [i32; 3]) -> Option<crate::platform::BlockState> {
            None
        }
        fn block_in_tag(&mut self, _: [i32; 3], _: &str) -> Option<bool> {
            None
        }
        fn height(&mut self, _: crate::platform::HeightmapType, _: i32, _: i32) -> Option<i32> {
            None
        }
        fn biome(&mut self, _: [i32; 3]) -> Option<crate::platform::BiomeKey> {
            None
        }
        fn apply_modifier(
            &mut self,
            _: &crate::platform::PlacementModifierRef,
            _: &mut dyn RandomSource,
            _: [i32; 3],
            _: &mut dyn FnMut([i32; 3]) -> Result<(), FeatureError>,
        ) -> Result<(), FeatureError> {
            unreachable!()
        }
    }

    /// `ConfigPlacementFilter.shouldPlace`.
    #[test]
    fn ore_is_placed_unless_the_rules_say_no() {
        let test = "glue::config::tests::ore_is_placed_unless_the_rules_say_no";
        isolated_assembly(test, || {
            for off in [false, true, false] {
                set_rules(Server {
                    disable_world_gen: off,
                    ..Server::default()
                });
                let mut placed = Vec::new();
                let mut put = |at| {
                    placed.push(at);
                    Ok(())
                };
                let mut draw = crate::platform::LegacyRandomSource::new(1);
                let done = ConfigFilter.modify(&mut Nowhere, &mut draw, [1, 2, 3], &mut put);
                assert!(done.is_ok());
                assert_eq!(placed.is_empty(), off);
            }
        });
    }
}
