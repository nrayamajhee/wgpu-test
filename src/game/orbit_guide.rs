//! Coaches the pilot from the runway to a lasting orbit. See [`OrbitGuide`].

use std::mem::discriminant;

use crate::game::{AttitudeMode, Telemetry};

/// Speed (m/s) along the ground at which to pitch up: 450 km/h.
const ROTATE: f64 = 125.;
/// Nose pitch (deg) to lift off with, and the most to point above the path low
/// down: the wings stall at 18°.
const LIFT_OFF: i32 = 12;
/// Speed (m/s) an ascent takes from the runway, with some to spare: a tidy one
/// uses ~1,800.
const ASCENT: f64 = 2_000.;
/// How far (m) above [`Telemetry::lowest_orbit`] the climb aims its highest
/// point.
const MARGIN: f64 = 500.;
/// Share of the lowest orbit's height below which the nose stays at the
/// steeper of [`OrbitGuide::CLIMB`]: the thick air.
const THICK: f64 = 0.3;
/// How far (deg) the nose may be off its pitch, and for how long (s), before
/// it's a warning. Long enough to swing up from the runway.
const OFF_PITCH: (f64, f64) = (10., 5.);
/// Time (s) allowed for the pilot to react to a cue.
const REACTION: f64 = 0.4;
/// Time (s) lost while W opens the throttle: half of the 2 s it takes.
const SPOOL: f64 = 1.;
/// Throttle under which it's as good as closed at the end of a burn: S held on
/// until it's shut goes over into reverse thrust.
const CLOSED: f64 = 0.3;
/// Descent (m/s) that counts as falling, not just levelling off at the top.
const FALLING: f64 = -5.;
/// Share of the lowest orbit's height under which a falling shuttle is too
/// deep in the air to save with a burn: it has to climb again.
const DEEP: f64 = 0.8;
/// How long (s) small taps go on trying to finish an orbit before it waits for
/// the highest point to come round.
const NUDGING: f64 = 30.;
/// Missing speed (m/s) too much for taps: after a release this early, the burn
/// goes on.
const NUDGEABLE: f64 = 60.;
/// Difference (m) between highest and lowest under which an orbit is circular.
const CIRCULAR: f64 = 1_000.;
/// How far (m) above [`Telemetry::lowest_orbit`] a burn should lift the lowest
/// point. A second too long on S as it ends (reverse thrust) takes 1 m/s off,
/// and 1 m/s lowers the far side by ~200 m.
const CLEAR: f64 = 250.;
/// Share of the lowest orbit's height the lowest point must drop under for an
/// orbit to be lost again, so skimming the air it doesn't come and go.
const LOST: f64 = 0.99;
/// How close (s) to the lowest point counts as being there.
const AT_LOWEST: f64 = 8.;
/// How long (s) [`Cue::Reached`] shows.
const CHEER: f64 = 8.;
/// How long (s) a cue that isn't urgent must hold before it replaces another,
/// so cues on an edge don't flicker.
const SETTLE: f64 = 0.4;
/// Step (m) the planned orbit's heights are rounded to, and how far off the
/// last one they must be to change it: over half a step, so a height on the
/// edge between two doesn't flicker.
const ROUNDED: (f64, f64) = (100., 70.);

/// Where to point the nose (deg above the horizon).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pitch {
  pub target: i32,
  pub now: i32,
  /// Past the steep part of the climb, flattening out.
  pub easing: bool,
}

/// What the pilot should do now. Those of [`Self::warns`] put right something
/// going wrong; the rest are the steps of the way up, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cue {
  /// Open the throttle.
  SpeedUp,
  /// Fast enough on the ground: raise the nose.
  PitchUp(Pitch),
  /// Airborne with the gear still down.
  GearUp,
  /// Climb with the nose at this pitch.
  Climb(Pitch),
  /// The path reaches high enough: close the throttle.
  CutEngines,
  /// Coasting: point the nose along the path.
  Prograde,
  /// Coasting: the orbit burn starts in this many seconds.
  BurnIn(u32),
  /// Near the top: open the throttle.
  Burn,
  /// Nearly at orbital speed: close the throttle.
  Release,
  /// Slightly too slow after the burn: small taps finish it.
  Nudge,
  /// In an orbit that lasts.
  Reached,
  /// Optional: seconds until the lowest point, where braking rounds the orbit.
  TrimIn(u32),
  /// Optional: at the lowest point, brake.
  Trim,
  /// Warning: the nose is too low for the climb.
  NoseUp(Pitch),
  /// Warning: the nose is too high for the climb.
  NoseDown(Pitch),
  /// Warning: heading far higher than it needs to.
  TooHigh,
  /// Warning: goes round but dips into the air; seconds until the highest
  /// point, where a burn lifts it.
  FallsBack(u32),
  /// Warning: past the top and coming down.
  Falling,
  /// Warning: not enough fuel left to get there.
  NoFuel,
}

impl Cue {
  /// Whether it's a warning rather than the next step.
  pub fn warns(self) -> bool {
    matches!(
      self,
      Self::NoseUp(_) | Self::NoseDown(_) | Self::TooHigh | Self::FallsBack(_) | Self::Falling | Self::NoFuel
    )
  }

  /// Which line (`0..=6`) of the pilot's note it belongs to, if any.
  pub fn step(self) -> Option<usize> {
    Some(match self {
      Self::SpeedUp | Self::PitchUp(_) => 0,
      Self::GearUp => 1,
      Self::Climb(pitch) | Self::NoseUp(pitch) | Self::NoseDown(pitch) => 1 + usize::from(pitch.easing),
      Self::CutEngines | Self::TooHigh => 3,
      Self::Prograde | Self::BurnIn(_) => 4,
      Self::Burn | Self::Release | Self::Nudge | Self::FallsBack(_) | Self::Falling => 5,
      Self::Reached | Self::TrimIn(_) | Self::Trim => 6,
      Self::NoFuel => return None,
    })
  }

  /// Whether a moment's delay would spoil it.
  fn urgent(self) -> bool {
    matches!(self, Self::CutEngines | Self::Burn | Self::Release)
  }
}

/// Follows a flight from its [`Telemetry`] and says what to do next to reach
/// orbit ([`Cue`]).
///
/// Heights are relative to [`Telemetry::lowest_orbit`], so it suits any
/// atmosphere. It works out where the flight is rather than counting steps
/// done: it can pick up a loaded game, or a failed attempt, halfway.
#[derive(Debug, Default)]
pub struct OrbitGuide {
  /// The path has reached high enough: coast and burn rather than climb.
  coasting: bool,
  /// Time (s) since the orbit burn was due, while it's on.
  burn: Option<f64>,
  /// The burn is over but for small taps: [`Cue::Release`] has been given.
  released: bool,
  /// How long (s) the nose has been off its climb pitch.
  off_pitch: f64,
  /// This flight has been below orbit, so reaching it is news (not so when
  /// spawned there).
  climbed: bool,
  /// In a safe orbit as of the last reading.
  safe: bool,
  /// This flight has been in a safe orbit.
  orbited: bool,
  /// How long (s) it's been in the orbit it climbed to.
  reached: f64,
  /// Coming home from orbit on purpose: nothing to say.
  homeward: bool,
  /// The orbit it climbed to is round, or that flight ended.
  finished: bool,
  /// The cue given.
  shown: Option<Cue>,
  /// A different cue, and how long (s) it's held.
  waiting: (Option<Cue>, f64),
  /// See [`Self::orbit`].
  orbit: Option<(f64, f64)>,
}

impl OrbitGuide {
  /// Nose pitch (deg) early in the climb, and on reaching the height of the
  /// lowest orbit. Heavy after take-off, the path climbs at under 20°, so any
  /// steeper comes close to a stall.
  pub const CLIMB: (f64, f64) = (30., 10.);

  /// Heights (m) for an orbit at `lowest_orbit`: where the climb starts to
  /// flatten, and what the path's highest point should reach.
  pub fn heights(lowest_orbit: f64) -> (f64, f64) {
    (THICK * lowest_orbit, lowest_orbit + MARGIN)
  }

  /// The cue for `telemetry`, `dt` s after the last; none when not flying or
  /// with nothing to say.
  pub fn update(&mut self, telemetry: Option<&Telemetry>, dt: f64) -> Option<Cue> {
    let Some(t) = telemetry else {
      self.end_flight();
      (self.shown, self.orbit) = (None, None);
      return None;
    };
    let next = self.read(t, dt);
    let same = |a: Option<Cue>, b: Option<Cue>| a.map(|c| discriminant(&c)) == b.map(|c| discriminant(&c));
    if same(next, self.shown) {
      self.shown = next;
      self.waiting = (None, 0.);
    } else {
      let held = if same(next, self.waiting.0) { self.waiting.1 + dt } else { 0. };
      self.waiting = (next, held);
      if held >= SETTLE || self.shown.is_none() || next.is_some_and(Cue::urgent) {
        self.shown = next;
      }
    }
    self.orbit = self.planned(t).map(|(low, high)| {
      let (step, off) = ROUNDED;
      let rounded = |height: f64, last: Option<f64>| {
        last.filter(|last| (height - last).abs() < off).unwrap_or((height / step).round() * step)
      };
      (rounded(low, self.orbit.map(|o| o.0)), rounded(high, self.orbit.map(|o| o.1)))
    });
    self.shown
  }

  /// Lowest and highest (m, to the nearest 100) of the orbit that doing what
  /// the guide says from here on leads to; none if it leads to none.
  pub fn orbit(&self) -> Option<(f64, f64)> {
    self.orbit
  }

  /// [`Self::orbit`] to the metre, as of the last [`Self::read`] of `t`.
  ///
  /// The burn rounds the orbit off at the path's highest point, so that's how
  /// high it will be, whatever the flight did to get there. The climb goes on
  /// until that point is at its target, unless it's past it already.
  fn planned(&self, t: &Telemetry) -> Option<(f64, f64)> {
    let target = Self::heights(t.lowest_orbit).1;
    if t.grounded {
      return Some((target, target));
    }
    if self.homeward || t.escaping || self.shown == Some(Cue::NoFuel) {
      return None;
    }
    let high = t.highest.map_or(t.altitude, |h| h.0);
    if self.safe {
      return Some((t.lowest?.0, high));
    }
    let high = if self.coasting { high } else { high.max(target) };
    Some((high, high))
  }

  /// Whether the pilot has made it: climbed to an orbit, and rounded it or
  /// ended the flight since.
  pub fn finished(&self) -> bool {
    self.finished
  }

  /// Forgets the flight, but not that it [`finished`](Self::finished).
  fn end_flight(&mut self) {
    *self = Self { finished: self.finished || self.reached > 0., shown: self.shown, waiting: self.waiting, orbit: self.orbit, ..Self::default() };
  }

  /// Nose pitch (deg, to the nearest 5) to climb with at `share` of the lowest
  /// orbit's height.
  fn climb_pitch(share: f64) -> i32 {
    let up = ((share - THICK) / (1. - THICK)).clamp(0., 1.);
    ((Self::CLIMB.0 + (Self::CLIMB.1 - Self::CLIMB.0) * up) / 5.).round() as i32 * 5
  }

  /// What `t` calls for right now.
  fn read(&mut self, t: &Telemetry, dt: f64) -> Option<Cue> {
    if t.grounded {
      self.end_flight();
      self.climbed = true;
      return Some(match t.speed {
        v if v < 30. && t.delta_v < ASCENT => Cue::NoFuel,
        v if v < ROTATE => Cue::SpeedUp,
        _ => Cue::PitchUp(Pitch { target: LIFT_OFF, now: t.pitch.round() as i32, easing: false }),
      });
    }
    let low = t.lowest_orbit;
    self.climbed |= t.altitude < low;
    let clear = match self.burn {
      _ if self.safe => LOST * low,
      Some(_) => low + CLEAR,
      None => low,
    };
    self.safe = t.orbit && t.lowest.is_some_and(|(height, _)| height >= clear);
    if self.safe {
      return self.in_orbit(t, dt);
    }
    // Pointed backwards after an orbit, or back in the air: it's landing.
    self.homeward |= self.orbited && (t.attitude == AttitudeMode::Retrograde || t.altitude < low);
    if self.homeward {
      return None;
    }
    // Speed along the ground still missing for an orbit at this height.
    let level = (t.speed * t.speed - t.climb * t.climb).max(0.).sqrt();
    let missing = (t.orbit_speed - level).max(0.);
    if t.delta_v < missing {
      return Some(Cue::NoFuel);
    }
    let (high, mut until_high) = t.highest.unwrap_or((t.altitude, 0.));
    if let Some(lap) = t.lap {
      // Going down round an orbit, the highest point of the path is just where
      // it is now: wait for the next top. Barely past one, that's a lap away.
      until_high = t.next_top.unwrap_or(lap);
    }
    if high >= low + MARGIN || t.orbit {
      self.coasting = true;
    } else if self.burn.is_none() && high < low && t.climb > 0. {
      // The air took too much off: climb on.
      self.coasting = false;
    }
    if t.altitude < DEEP * low && t.climb < FALLING {
      (self.coasting, self.burn) = (false, None);
    }
    if self.coasting {
      self.to_orbit(t, missing, high, until_high, dt)
    } else {
      Some(self.climbing(t, dt))
    }
  }

  /// Cues for the climb through the air.
  fn climbing(&mut self, t: &Telemetry, dt: f64) -> Cue {
    if t.gear && t.above_ground > 20. && t.climb > 2. {
      return Cue::GearUp;
    }
    if t.throttle < 0.3 {
      return Cue::SpeedUp;
    }
    let share = t.altitude / t.lowest_orbit.max(1.);
    let mut target = Self::climb_pitch(share);
    if share < 2. * THICK {
      // Where there's air enough to stall, the nose rises only as the path
      // does.
      let path = (t.climb / t.speed.max(1.)).clamp(-1., 1.).asin().to_degrees().max(0.);
      target = target.min((path as i32 + LIFT_OFF) / 5 * 5);
    }
    let pitch = Pitch { target, now: t.pitch.round() as i32, easing: share >= THICK };
    let off = f64::from(target) - t.pitch;
    self.off_pitch = if off.abs() > OFF_PITCH.0 { self.off_pitch + dt } else { 0. };
    if self.off_pitch < OFF_PITCH.1 {
      Cue::Climb(pitch)
    } else if off > 0. {
      Cue::NoseUp(pitch)
    } else {
      Cue::NoseDown(pitch)
    }
  }

  /// Cues for coasting to the highest point (`high` m, `until_high` s ahead)
  /// and burning there for the `missing` speed (m/s).
  fn to_orbit(&mut self, t: &Telemetry, missing: f64, high: f64, until_high: f64, dt: f64) -> Option<Cue> {
    let low = t.lowest_orbit;
    // Half the burn before the highest point and half after, so what it
    // climbs before, it loses after.
    let lead = 0.5 * missing / t.push.max(1e-3) + SPOOL + REACTION;
    if t.orbit && !self.released && t.throttle < 0.1 && self.burn.is_some_and(|lasted| lasted > NUDGING) {
      // The top went by without a burn.
      self.burn = None;
    }
    if self.burn.is_none() && until_high <= lead && t.climb >= FALLING {
      (self.burn, self.released) = (Some(0.), false);
    }
    if let Some(burning) = &mut self.burn {
      *burning += dt;
      let lasted = *burning;
      if t.throttle > 0.1 && high > low + MARGIN + 4. * low {
        self.burn = None;
        return Some(Cue::TooHigh);
      }
      // Once let go, winding down takes less and less: that's no reason to
      // open up again.
      if t.throttle < 0.1 && missing > NUDGEABLE {
        self.released = false;
      }
      if !self.released && missing > t.wind_down + REACTION * t.push * t.throttle {
        return Some(if t.climb < FALLING && t.throttle < 0.1 && !t.orbit { Cue::Falling } else { Cue::Burn });
      }
      self.released = true;
      if t.throttle > CLOSED {
        return Some(Cue::Release);
      }
      if lasted < NUDGING {
        return Some(Cue::Nudge);
      }
      self.burn = None;
    }
    let seconds = |s: f64| s.max(0.).round() as u32;
    Some(if t.orbit {
      Cue::FallsBack(seconds(until_high - lead))
    } else if t.climb < FALLING {
      Cue::Falling
    } else if t.throttle > 0.05 {
      if high > low + MARGIN + low { Cue::TooHigh } else { Cue::CutEngines }
    } else if t.attitude != AttitudeMode::Prograde {
      Cue::Prograde
    } else {
      Cue::BurnIn(seconds(until_high - lead))
    })
  }

  /// Cues once in an orbit that lasts: stop there, then round it off.
  fn in_orbit(&mut self, t: &Telemetry, dt: f64) -> Option<Cue> {
    self.coasting = true;
    // The burn stays on for a while: if S held too long spoils the orbit
    // again, small taps mend it right here at the top.
    self.burn = self.burn.map(|lasted| lasted + dt).filter(|&lasted| lasted < NUDGING);
    self.released = true;
    self.homeward = false;
    if self.climbed && self.reached == 0. && t.throttle > CLOSED {
      return Some(Cue::Release);
    }
    self.orbited = true;
    if self.climbed && self.reached < CHEER {
      self.reached += dt.max(f64::MIN_POSITIVE);
      return Some(Cue::Reached);
    }
    let ((high, _), (low, until_low)) = (t.highest?, t.lowest?);
    if high - low < CIRCULAR {
      self.finished |= self.climbed;
      return None;
    }
    // Just past the lowest point, the next is a whole lap ahead.
    let lap = t.lap.unwrap_or(f64::INFINITY);
    Some(if until_low < AT_LOWEST || until_low > lap - AT_LOWEST { Cue::Trim } else { Cue::TrimIn(until_low.round() as u32) })
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::game::flight::tests::{on_ground, roll};
  use crate::game::flight::Controls;
  use crate::game::{Environment, Flight, Gravity, Pose};
  use nalgebra::{UnitQuaternion, Vector3};

  const R: f64 = 63_700.;
  const DT: f64 = 1. / 60.;

  /// A flight in the game's air (`top` m high), flown by a pilot who does only
  /// what the guide says.
  struct Pilot {
    flight: Flight,
    pose: Pose,
    guide: OrbitGuide,
    env: Environment,
    gravity: Gravity,
    /// The cues given, each once while it lasts.
    cues: Vec<Cue>,
    /// The orbits planned, each once while it lasts, after the cue then given.
    orbits: Vec<(Option<Cue>, Option<(f64, f64)>)>,
    /// How long (tenths of a second) it takes to act on a cue, and those not
    /// acted on yet.
    reaction: usize,
    coming: std::collections::VecDeque<Option<Cue>>,
    telemetry: Telemetry,
    time: f64,
    /// When the guide last had the telemetry.
    told: f64,
  }

  impl Pilot {
    /// Just off the runway: 200 m up, level at 600 km/h, the gear down.
    fn new(top: f64, reaction: usize) -> Self {
      let mut flight = Flight::default();
      flight.throttle = 1.;
      Self {
        flight,
        pose: Pose {
          position: Vector3::new(0., R + 200., 0.),
          velocity: Vector3::new(0., 0., -170.),
          attitude: UnitQuaternion::identity(),
          grounded: false,
        },
        guide: OrbitGuide::default(),
        env: Environment::with_air(top, top / 8.),
        gravity: Gravity::new(Vector3::zeros(), R),
        cues: vec![],
        orbits: vec![],
        reaction,
        coming: Default::default(),
        telemetry: Telemetry::default(),
        time: 0.,
        told: 0.,
      }
    }

    /// Flies a tenth of a second (a whole one in a long wait, as each
    /// prediction takes a while) as `obey` answers the cue.
    fn fly(&mut self, obey: &impl Fn(Option<Cue>, &Telemetry, f64, &mut Flight) -> Controls) -> Option<Cue> {
      let path = self.flight.predict(&self.pose, 0., &self.gravity, &self.env, 300., |_| R);
      let mut t = Telemetry::read(&self.flight, &self.pose, &self.gravity, Vector3::x(), R, Some(&path));
      t.lowest_orbit = self.env.top;
      let cue = self.guide.update(Some(&t), self.time - self.told);
      self.told = self.time;
      if self.orbits.last().is_none_or(|last| last.1 != self.guide.orbit()) {
        self.orbits.push((cue, self.guide.orbit()));
      }
      if let Some(cue) = cue {
        if self.cues.last().is_none_or(|last| discriminant(last) != discriminant(&cue)) {
          self.cues.push(cue);
        }
      }
      self.coming.push_back(cue);
      let acted = if self.coming.len() > self.reaction { self.coming.pop_front().flatten() } else { None };
      let controls = obey(acted, &t, self.time, &mut self.flight);
      let waiting = matches!(cue, Some(Cue::BurnIn(s) | Cue::TrimIn(s) | Cue::FallsBack(s)) if s > 15);
      let tenths = if waiting { 10 } else { 1 };
      for _ in 0..6 * tenths {
        if self.pose.grounded {
          roll(&mut self.flight, &mut self.pose, &controls, DT);
          continue;
        }
        let (v, attitude) = self.flight.step(&self.pose, &controls, &self.gravity, &self.env, DT);
        self.pose = Pose { velocity: v, position: self.pose.position + v * DT, attitude, ..self.pose };
      }
      self.telemetry = t;
      self.time += 0.1 * f64::from(tenths);
      cue
    }

    fn gave(&self, cue: Cue) -> bool {
      self.cues.iter().any(|c| discriminant(c) == discriminant(&cue))
    }
  }

  /// Presses just the keys the cue names.
  fn obey(cue: Option<Cue>, t: &Telemetry, time: f64, flight: &mut Flight) -> Controls {
    let tap = f64::from(time % 0.8 < 0.2);
    let keys = |throttle: f64, pitch: f64| Controls { throttle, turn: Vector3::new(pitch, 0., 0.), ..Default::default() };
    // Tapping up or down until the nose is about there.
    let steer = |target: i32| {
      let off = f64::from(target) - t.pitch;
      if off.abs() > 2. { off.signum() * (off.abs() / 10.).min(1.) } else { 0. }
    };
    match cue {
      Some(Cue::GearUp) => {
        flight.gear = false;
        keys(1., 0.)
      }
      Some(Cue::PitchUp(pitch) | Cue::Climb(pitch) | Cue::NoseUp(pitch) | Cue::NoseDown(pitch)) => keys(1., steer(pitch.target)),
      Some(Cue::SpeedUp | Cue::Burn | Cue::Falling) => keys(1., 0.),
      Some(Cue::CutEngines | Cue::Release | Cue::TooHigh) => keys(-1., 0.),
      Some(Cue::Prograde) => {
        flight.set_attitude(AttitudeMode::Prograde);
        keys(0., 0.)
      }
      Some(Cue::Nudge) => keys(tap, 0.),
      Some(Cue::Trim) => keys(-tap, 0.),
      _ => keys(0., 0.),
    }
  }

  /// Follows the guide until it's `finished`, or `limit` s.
  fn follow(pilot: &mut Pilot, limit: f64) {
    while !pilot.guide.finished() && pilot.time < limit {
      pilot.fly(&obey);
      assert!(pilot.telemetry.altitude > 0., "crashed: {:?}", pilot.cues);
    }
  }

  /// Doing only what the guide says, in air `top` m high, reaches a round
  /// orbit without a warning.
  fn reaches_a_round_orbit(top: f64, reaction: usize) {
    let mut pilot = Pilot::new(top, reaction);
    follow(&mut pilot, 1_500.);
    let t = &pilot.telemetry;
    let (high, low) = (t.highest.unwrap().0, t.lowest.map_or(f64::NAN, |l| l.0));
    let how = format!("{low:.0} x {high:.0} m, {:.0}% fuel, {:.0} s: {:?}", 100. * t.fuel, pilot.time, pilot.cues);
    assert!(pilot.guide.finished() && t.safe_orbit() && high - low < CIRCULAR, "{how}");
    assert!(t.fuel > 0.25, "{how}");
    assert!(!pilot.cues.iter().any(|c| c.warns()), "nothing went wrong: {how}");
    // The steps come in the note's order, without going back.
    let steps: Vec<_> = pilot.cues.iter().filter_map(|c| c.step()).collect();
    assert!(steps.is_sorted() && steps.last() == Some(&6), "{how}");
    assert!(pilot.cues.iter().filter(|&&c| c == Cue::Burn).count() <= 2, "no flickering: {how}");
    // The orbit goes through the height planned when the burn began.
    // (Letting go of W late raises its far side.)
    let orbits = &pilot.orbits;
    assert_eq!(orbits[0].1, Some((top + MARGIN, top + MARGIN)), "the climb's target at first");
    let burn = orbits.iter().rfind(|(cue, _)| cue.is_some_and(|c| c.step() < Some(5))).unwrap().1.unwrap().1;
    let near = f64::max(200., 0.015 * top);
    assert!(burn > low - near && burn < high + near, "{burn} planned: {how}, {orbits:?}");
    let back = orbits.windows(3).filter(|o| o[0].1 == o[2].1).count();
    assert!(back <= 5, "no flickering: {orbits:?}");
  }

  #[test]
  fn doing_only_what_it_says_reaches_a_round_orbit() {
    reaches_a_round_orbit(16_000., 0);
  }

  #[test]
  fn a_slow_pilot_reaches_a_round_orbit() {
    reaches_a_round_orbit(16_000., 7);
  }

  #[test]
  fn thin_air_has_a_low_orbit() {
    reaches_a_round_orbit(3_000., 3);
  }

  #[test]
  fn thick_air_has_a_high_orbit() {
    reaches_a_round_orbit(20_000., 3);
  }

  /// From the runway up without a stall, or touching down again.
  fn takes_off(reaction: usize) {
    let mut pilot = Pilot::new(16_000., reaction);
    (pilot.flight, pilot.pose) = (Flight::default(), on_ground());
    while !pilot.guide.coasting {
      let cue = pilot.fly(&obey);
      let t = &pilot.telemetry;
      assert!(!t.stalled, "stalled at {:.0} s, {:.0} km/h, {:.0} m, pitch {:.0}, attack {:.0}: {cue:?}", pilot.time, t.speed * 3.6, t.altitude, t.pitch, t.attack);
      assert!(pilot.time < 90., "{:?}", pilot.cues);
    }
    let steps: Vec<_> = pilot.cues.iter().filter_map(|c| c.step()).collect();
    assert!(steps.is_sorted() && steps[0] == 0, "never back on the ground: {:?}", pilot.cues);
    println!("coasting after {:.0} s with {:.0}% fuel", pilot.time, 100. * pilot.telemetry.fuel);
  }

  #[test]
  fn from_the_runway_it_takes_off_without_stalling() {
    takes_off(0);
  }

  #[test]
  fn a_slow_pilot_takes_off_without_stalling() {
    takes_off(5);
  }

  #[test]
  fn burning_on_warns_its_too_high_and_still_gets_there() {
    // Deaf to the first call to cut the engines.
    let mut pilot = Pilot::new(16_000., 3);
    let deaf = |cue: Option<Cue>, t: &Telemetry, time: f64, flight: &mut Flight| {
      obey(if cue == Some(Cue::CutEngines) { Some(Cue::SpeedUp) } else { cue }, t, time, flight)
    };
    while !pilot.gave(Cue::TooHigh) && pilot.time < 200. {
      pilot.fly(&deaf);
    }
    assert!(pilot.gave(Cue::TooHigh), "{:?}", pilot.cues);
    assert!(pilot.guide.orbit().unwrap().1 > 32_000., "the orbit planned is as much too high: {:?}", pilot.guide.orbit());
    follow(&mut pilot, 2_500.);
    assert!(pilot.guide.finished() && pilot.telemetry.safe_orbit(), "{:?}", pilot.cues);
  }

  #[test]
  fn an_orbit_dipping_into_the_air_warns_until_a_burn_at_the_top_saves_it() {
    // From 20 km up, down to 14.4 km on the far side.
    let mut pilot = Pilot::new(16_000., 3);
    let (top, bottom) = (R + 20_000., R + 14_400.);
    let speed = (pilot.gravity.surface_g * R * R * (2. / top - 2. / (top + bottom))).sqrt();
    pilot.pose = Pose { position: Vector3::new(0., top, 0.), velocity: Vector3::new(0., 0., -speed), ..pilot.pose };
    (pilot.flight.throttle, pilot.flight.gear) = (0., false);
    pilot.flight.set_attitude(AttitudeMode::Prograde);
    while pilot.time < 59.95 {
      pilot.fly(&|_, _, _, _| Controls::default());
    }
    assert!(pilot.telemetry.orbit && !pilot.telemetry.safe_orbit(), "goes round, but not for long: {:?} {:?}", pilot.telemetry.lowest, pilot.telemetry.impact);
    let Some(Cue::FallsBack(wait)) = pilot.guide.shown else { panic!("{:?}", pilot.cues) };
    // Coasting on, it does go over the next top about then.
    let (mut flight, mut pose, mut climbed, mut time) = (pilot.flight.clone(), pilot.pose, false, 0.);
    loop {
      let climb = pose.velocity.dot(&pilot.gravity.up(pose.position));
      if climbed && climb <= 0. {
        break;
      }
      climbed |= climb > 0.;
      let (v, attitude) = flight.step(&pose, &Controls::default(), &pilot.gravity, &pilot.env, DT);
      pose = Pose { velocity: v, position: pose.position + v * DT, attitude, ..pose };
      time += DT;
      assert!(time < 600., "never over the top");
    }
    assert!((f64::from(wait) - time).abs() < 10., "burn in {wait} s, over the top in {time:.0} s");
    follow(&mut pilot, 2_500.);
    assert!(pilot.telemetry.safe_orbit(), "{:?}", pilot.cues);
  }

  #[test]
  fn missing_the_burn_warns_its_falling() {
    let mut pilot = Pilot::new(16_000., 3);
    let asleep = |cue: Option<Cue>, t: &Telemetry, time: f64, flight: &mut Flight| {
      obey(if cue == Some(Cue::Burn) { None } else { cue }, t, time, flight)
    };
    while !pilot.gave(Cue::Falling) && pilot.time < 200. {
      pilot.fly(&asleep);
    }
    assert!(pilot.gave(Cue::Falling), "{:?}", pilot.cues);
    // Waking up then still saves it.
    follow(&mut pilot, 2_500.);
    assert!(pilot.telemetry.safe_orbit(), "{:?}", pilot.cues);
  }

  /// Climbing under full thrust at 1 km with the nose at `pitch`.
  fn climbing(pitch: f64) -> Telemetry {
    Telemetry {
      speed: 300.,
      climb: 180.,
      altitude: 1_000.,
      above_ground: 1_000.,
      orbit_speed: 1_250.,
      lowest_orbit: 4_000.,
      pitch,
      throttle: 1.,
      push: 30.,
      delta_v: 3_000.,
      highest: Some((1_500., 10.)),
      impact: Some(30.),
      ..Telemetry::default()
    }
  }

  /// The cue after `seconds` of the same `t`.
  fn after(guide: &mut OrbitGuide, t: &Telemetry, seconds: usize) -> Option<Cue> {
    (0..seconds * 10).map(|_| guide.update(Some(t), 0.1)).last().flatten()
  }

  #[test]
  fn a_nose_off_its_pitch_or_an_empty_tank_warns() {
    let steep = &mut OrbitGuide::default();
    assert_eq!(after(steep, &climbing(65.), 2), Some(Cue::Climb(Pitch { target: 30, now: 65, easing: false })), "time to correct it first");
    assert_eq!(after(steep, &climbing(65.), 5), Some(Cue::NoseDown(Pitch { target: 30, now: 65, easing: false })));
    assert_eq!(after(steep, &climbing(32.), 2), Some(Cue::Climb(Pitch { target: 30, now: 32, easing: false })), "and it clears");
    assert_eq!(after(&mut OrbitGuide::default(), &climbing(5.), 8), Some(Cue::NoseUp(Pitch { target: 30, now: 5, easing: false })));
    let dry = Telemetry { delta_v: 500., ..climbing(30.) };
    assert_eq!(after(&mut OrbitGuide::default(), &dry, 1), Some(Cue::NoFuel));
  }

  #[test]
  fn the_planned_orbit_follows_the_flight() {
    let planned = |guide: &mut OrbitGuide, t: &Telemetry| {
      after(guide, t, 1);
      guide.orbit()
    };
    let guide = &mut OrbitGuide::default();
    let climb = climbing(30.);
    assert_eq!(planned(guide, &climb), Some((4_500., 4_500.)), "climbing on to the target");
    let past = Telemetry { highest: Some((5_240., 40.)), ..climb.clone() };
    assert_eq!(planned(guide, &past), Some((5_200., 5_200.)), "too long on the engines");
    let edge = Telemetry { highest: Some((5_260., 40.)), ..climb.clone() };
    assert_eq!(planned(guide, &edge), Some((5_200., 5_200.)), "no flicker on an edge");
    let sunk = Telemetry { highest: Some((4_310., 20.)), throttle: 0., ..climb.clone() };
    assert_eq!(planned(guide, &sunk), Some((4_300., 4_300.)), "the air took some off");
    let orbit = Telemetry { orbit: true, lowest: Some((4_120., 80.)), highest: Some((4_690., 200.)), ..sunk.clone() };
    assert_eq!(planned(guide, &orbit), Some((4_100., 4_700.)), "the orbit it's in");
    assert_eq!(planned(guide, &Telemetry { escaping: true, orbit: false, ..sunk }), None, "leaving");
    assert_eq!(planned(&mut OrbitGuide::default(), &Telemetry { delta_v: 100., ..climb }), None, "out of fuel");
    assert_eq!(guide.update(None, 0.1), None);
    assert_eq!(guide.orbit(), None, "not aboard");
  }

  #[test]
  fn on_the_ground_it_waits_for_fuel_and_speed() {
    let at = |speed: f64, delta_v: f64| Telemetry { grounded: true, gear: true, speed, delta_v, ..climbing(0.) };
    let guide = &mut OrbitGuide::default();
    assert_eq!(after(guide, &at(0., 500.), 1), Some(Cue::NoFuel));
    assert_eq!(after(guide, &at(0., 3_200.), 1), Some(Cue::SpeedUp));
    assert_eq!(after(guide, &at(130., 3_100.), 1), Some(Cue::PitchUp(Pitch { target: 12, now: 0, easing: false })));
    assert_eq!(guide.update(None, 0.1), None, "not aboard");
    assert!(!guide.finished());
  }

  #[test]
  fn spawned_in_orbit_it_stays_quiet_and_so_it_does_coming_home() {
    let orbit = Telemetry {
      speed: 1_220.,
      climb: 0.,
      altitude: 4_250.,
      highest: Some((4_280., 260.)),
      next_top: Some(260.),
      lowest: Some((4_220., 87.)),
      impact: None,
      orbit: true,
      lap: Some(350.),
      throttle: 0.,
      ..climbing(0.)
    };
    let guide = &mut OrbitGuide::default();
    assert_eq!(after(guide, &orbit, 20), None);
    assert!(!guide.finished(), "spawning there isn't reaching it");
    let home = Telemetry { attitude: AttitudeMode::Retrograde, lowest: Some((3_000., 170.)), throttle: 1., ..orbit.clone() };
    assert_eq!(after(guide, &home, 5), None);
    let down = Telemetry { altitude: 2_000., climb: -80., orbit: false, lowest: None, impact: Some(20.), ..home };
    assert_eq!(after(guide, &down, 5), None);
    // One spoiled by accident does get a warning.
    let spoiled = Telemetry { lowest: Some((3_000., 170.)), ..orbit };
    assert!(matches!(after(&mut OrbitGuide::default(), &spoiled, 5), Some(Cue::FallsBack(_))));
  }
}
