//! Saved games, apart from saved worlds. See [`GameSaves`].
//!
//! A world save (`world.saves`, the World Builder's) is a planet's settings. A
//! game save (`game.saves`) is a game in progress on one: where the player and
//! the shuttle are, the shuttle's flight, and a copy of the world's settings
//! ([`GameSave`]). Games are named like `game-3f9a1c0b`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use fluid::{Context, Signal};

use crate::game::GameSave;
use crate::ui::world_generator::{generate_id, read_json, write_json};
use crate::ui::WorldGeneratorState;

/// `localStorage` key of the saved games (`name -> GameSave`).
const GAMES_STORAGE_KEY: &str = "game.saves";

/// Reactive store of the saved games, and the requests between the menus and
/// the frame loop: save the running game ([`Self::save_as`]), or load one.
pub struct GameSaves {
  /// All saved games keyed by save name.
  games: Rc<Signal<BTreeMap<String, GameSave>>>,
  /// The running game's save, once it's loaded or saved: saving again
  /// overwrites it.
  current: Rc<Signal<Option<String>>>,
  /// A game being loaded, until the frame loop puts it back.
  restore: RefCell<Option<GameSave>>,
  /// Set by [`Self::save_as`] and consumed by the frame loop.
  save_requested: Cell<bool>,
  /// The name the requested save goes under ([`Self::save_as`]).
  save_name: RefCell<Option<String>>,
  /// The name last saved, for the pause menu to say so.
  last_saved: Rc<Signal<Option<String>>>,
  /// Monotonic counter used to guarantee unique generated `game-…` names.
  id_nonce: Cell<u32>,
}

impl GameSaves {
  /// The saved games in `localStorage`.
  pub fn new(ctx: &Context) -> Self {
    let games = read_json::<BTreeMap<String, GameSave>>(GAMES_STORAGE_KEY).unwrap_or_default();
    Self {
      games: ctx.create_signal(games),
      current: ctx.create_signal(None),
      restore: RefCell::new(None),
      save_requested: Cell::new(false),
      save_name: RefCell::new(None),
      last_saved: ctx.create_signal(None),
      id_nonce: Cell::new(0),
    }
  }

  /// Saved game names, the latest saved first.
  pub fn names(&self) -> Vec<String> {
    self.games.with(|games| {
      let mut named: Vec<_> = games.iter().map(|(name, g)| (g.saved_at, name.clone())).collect();
      named.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
      named.into_iter().map(|(_, name)| name).collect()
    })
  }

  /// Whether any game is saved.
  pub fn has_games(&self) -> bool {
    self.games.with(|g| !g.is_empty())
  }

  /// The saved game `name`'s world name and when it was saved (ms since 1970).
  pub fn summary(&self, name: &str) -> Option<(String, f64)> {
    self.games.with(|g| g.get(name).map(|g| (g.world.clone(), g.saved_at)))
  }

  /// Loads the saved game `name`: launches its world, and has the frame loop
  /// put the player and the shuttle back ([`Self::take_restore`]). Saving
  /// then overwrites it. `false` if there's no such game.
  pub fn load(&self, name: &str, world_gen: &WorldGeneratorState) -> bool {
    let Some(game) = self.games.with(|g| g.get(name).cloned()) else {
      return false;
    };
    self.current.set(Some(name.to_owned()));
    self.last_saved.set_if_changed(None);
    if game.vehicle.is_some() {
      world_gen.show_paint(game.paint);
    }
    world_gen.launch_planet(game.planet.clone(), &game.world);
    *self.restore.borrow_mut() = Some(game);
    true
  }

  /// Opens the saved game `name`'s world in the World Builder, to edit
  /// ([`WorldGeneratorState::edit_planet`]); the game itself is untouched.
  /// `false` if there's no such game.
  pub fn edit_world(&self, name: &str, world_gen: &WorldGeneratorState) -> bool {
    let Some((planet, world)) = self.games.with(|g| g.get(name).map(|g| (g.planet.clone(), g.world.clone()))) else {
      return false;
    };
    world_gen.edit_planet(planet, &world);
    true
  }

  /// Whether a game is waiting to be put back.
  pub fn restoring(&self) -> bool {
    self.restore.borrow().is_some()
  }

  /// Which way the player is in the game to put back ([`GameSave::place`]).
  pub fn restoring_to(&self) -> Option<nalgebra::Vector3<f64>> {
    self.restore.borrow().as_ref().map(GameSave::place)
  }

  /// The game to put back, once.
  pub fn take_restore(&self) -> Option<GameSave> {
    self.restore.borrow_mut().take()
  }

  /// A new game starts (from the World Builder): the next save is a new one.
  pub fn new_game(&self) {
    self.current.set_if_changed(None);
    self.last_saved.set_if_changed(None);
  }

  /// A name no game has, like `game-3f9a1c0b`.
  pub fn fresh_name(&self) -> String {
    self.games.with(|games| generate_id("game", games, &self.id_nonce))
  }

  /// The running game's save, if it has one.
  pub fn current(&self) -> Option<String> {
    self.current.cloned()
  }

  /// Asks the frame loop to save the running game as `name` (trimmed; blank
  /// gets a fresh name), over any game of that name. The running game saves
  /// there from then on.
  pub fn save_as(&self, name: &str) {
    let name = name.trim();
    let name = if name.is_empty() { self.fresh_name() } else { name.to_owned() };
    *self.save_name.borrow_mut() = Some(name);
    self.save_requested.set(true);
  }

  /// A pending save request, once.
  pub fn take_save_request(&self) -> bool {
    self.save_requested.replace(false)
  }

  /// Saves `game` under the name [`Self::save_as`] asked for, else as the
  /// running game's save, else as a new `game-…` one, and returns its name.
  pub fn store(&self, game: GameSave) -> String {
    let mut games = self.games.cloned();
    let asked = self.save_name.borrow_mut().take();
    let name = asked
      .or_else(|| self.current.cloned())
      .unwrap_or_else(|| generate_id("game", &games, &self.id_nonce));
    games.insert(name.clone(), game);
    write_json(GAMES_STORAGE_KEY, &games);
    self.games.set(games);
    self.current.set(Some(name.clone()));
    self.last_saved.set(Some(name.clone()));
    name
  }

  /// The name last saved, while the pause menu is up.
  pub fn last_saved(&self) -> Option<String> {
    self.last_saved.cloned()
  }

  /// Forgets [`Self::last_saved`], as the game goes on.
  pub fn clear_last_saved(&self) {
    self.last_saved.set_if_changed(None);
  }

  /// Deletes the saved game `name`, returning `false` if no such game exists.
  /// If it was the running game's save, the next save creates a new slot.
  pub fn delete(&self, name: &str) -> bool {
    let mut games = self.games.cloned();
    if games.remove(name).is_none() {
      return false;
    }
    write_json(GAMES_STORAGE_KEY, &games);
    self.games.set(games);
    if self.current.with(|c| c.as_deref() == Some(name)) {
      self.current.set(None);
    }
    true
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::{BodyState, FlightState, Settings, ThrottleMode};
  use crate::renderer::{CloudQuality, Graded, GrassQuality, Level, Quality, ShadowQuality};
  use crate::ui::Units;
  use crate::world::{PlanetParams, SkyParams};

  fn game(saved_at: f64) -> GameSave {
    let still = BodyState { position: [0., 1., 0.], velocity: [0.; 3], rotation: [0., 0., 0., 1.], spin: [0.; 3] };
    GameSave {
      world: "world-1".to_owned(),
      planet: PlanetParams::default(),
      saved_at,
      planet_rotation: [0., 0., 0., 1.],
      in_shuttle: true,
      player: None,
      shuttle: still,
      flight: FlightState::default(),
      vehicle: None,
      driving: false,
      airfield: None,
      door_open: false,
      first_person: false,
      view: None,
      paint: Default::default(),
      battery: 1.,
      setup: Default::default(),
      settings: None,
      time: None,
      air: None,
    }
  }

  #[test]
  fn saving_again_overwrites_until_a_new_game_starts() {
    let saves = GameSaves::new(&Context::new());
    let first = saves.store(game(1.));
    assert!(first.starts_with("game-"));
    assert_eq!(saves.store(game(2.)), first, "the same game saves over itself");
    saves.new_game();
    let second = saves.store(game(3.));
    assert_ne!(second, first);
    assert_eq!(saves.names(), vec![second.clone(), first.clone()], "latest first");
    assert!(saves.delete(&second));
    assert_eq!(saves.names(), vec![first.clone()]);
    // Deleting the running game's save: the next save is a new one.
    let third = saves.store(game(4.));
    assert_ne!(third, second);

    // Save As: a new name, kept for later saves.
    assert!(saves.fresh_name().starts_with("game-"));
    saves.save_as("  Lunar run ");
    assert!(saves.take_save_request());
    assert_eq!(saves.store(game(5.)), "Lunar run");
    assert_eq!(saves.store(game(6.)), "Lunar run", "saving again saves over it");
    assert_eq!(saves.names().len(), 3, "the earlier save stays");
    // Saving over another game makes it the running game's save.
    saves.save_as(&first);
    assert_eq!(saves.store(game(7.)), first);
    assert_eq!(saves.store(game(7.5)), first);
    saves.save_as("Lunar run");
    assert_eq!(saves.store(game(7.)), "Lunar run");
    assert_eq!(saves.current().as_deref(), Some("Lunar run"));
    // A blank name gets a fresh one.
    saves.save_as("   ");
    assert!(saves.store(game(8.)).starts_with("game-"));
    assert_eq!(saves.names().len(), 4);
  }

  #[test]
  fn saves_keep_their_settings_and_older_ones_still_load() {
    let quality = Quality { shadows: ShadowQuality { resolution: 4096., ..ShadowQuality::default().at(Level::Custom) }, scale: 1.5, grass: GrassQuality { reach: 80., ..GrassQuality::default().at(Level::Custom) }, clouds: CloudQuality::default().at(Level::Off), ..Quality::default() };
    let own = Settings { lens: 35., quality, units: Units::Metric, throttle_mode: ThrottleMode::Hold, path: true, marker: crate::game::Marker::Orbit, orbit_note: true, orbit_guide: false };
    let save = game(1.).with_settings(own).under(&SkyParams { sun_hours: 13.5, moon_days: 3., height: 6_000., ..Default::default() });
    assert_eq!(serde_json::from_str::<GameSave>(&serde_json::to_string(&save).unwrap()).unwrap(), save);
    assert_eq!((save.air_height(9_000.), save.time.unwrap().sun_hours), (6_000., 13.5));
    // One from when the air was 8 km high by default stays in it.
    let lower = game(1.).under(&SkyParams { height: 8_000., ..Default::default() });
    assert_eq!(lower.air_height(SkyParams::default().height), 8_000.);
    // A setting it doesn't have is the default, and doesn't stop it loading.
    assert_eq!(serde_json::from_str::<Settings>(r#"{"quality": {"shadows": {}}}"#).unwrap(), Settings::default());

    // The airfield's labels and lines were shown apart.
    assert_eq!(serde_json::from_str::<Settings>(r#"{"marker": true, "landing": "Orbit"}"#).unwrap().marker, crate::game::Marker::Orbit);

    // Grass was only on or off, then only a level.
    for (was, level) in [("true", Level::High), ("false", Level::Off), (r#""Low""#, Level::Low)] {
      assert_eq!(serde_json::from_str::<Quality>(&format!(r#"{{"grass": {was}}}"#)).unwrap(), Quality { grass: GrassQuality::default().at(level), ..Quality::default() });
    }

    let mut old = serde_json::to_value(game(1.)).unwrap();
    let fields = old.as_object_mut().unwrap();
    // From before the car, and when the walk could be chosen.
    fields.remove("vehicle");
    fields.remove("driving");
    fields.remove("paint");
    fields.remove("battery");
    fields.remove("setup");
    fields.remove("settings");
    fields.remove("air");
    old["moveset"] = serde_json::json!({ "Walk": "Walk Formal" });
    let old = serde_json::from_value::<GameSave>(old).unwrap();
    assert_eq!(old, game(1.));
    let loaded = [SkyParams::default().height, 8_000., 5_000.].map(|set| old.air_height(set));
    assert_eq!(loaded, [4_000., 4_000., 5_000.], "flown in the air there was by default, or that was set");
  }
}
