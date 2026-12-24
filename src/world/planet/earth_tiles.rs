//! Brings in the real Earth's tiles as patches come to need them. See [`Broker`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::earth::{FaceIndex, TileId, Tiles};

/// Where tiles come from.
pub(super) trait TileSource {
  /// How many more tiles it can take on now.
  fn room(&self) -> usize;
  /// Asks for a tile: [`Self::poll`] gives it sooner or later, or says why not.
  fn request(&mut self, id: TileId);
  /// What has come in since the last call.
  fn poll(&mut self) -> Vec<(TileId, Arrival)>;
}

/// What came of a request.
pub(super) enum Arrival {
  Tile(Rc<[u16]>),
  /// It was lost on the way, with a worker: ask again.
  Dropped,
  /// It can't be had for now.
  Failed(String),
}

/// Knows which tiles are needed, on their way and here, on the main thread.
///
/// Whoever wants to build something asks every frame whether its tiles are here
/// ([`Self::ready`]). While they aren't, asking is what fetches them, nearest first; what
/// nobody asks for any more isn't fetched. A tile that can't be had counts as here for a
/// while, so that the ground is built from coarser ones, and is asked for again after.
pub(super) struct Broker {
  /// The main thread's tiles, those that everyone else gets copies of.
  tiles: Rc<Tiles>,
  source: RefCell<Box<dyn TileSource>>,
  /// Tiles asked for since the last [`Self::update`], and how soon (lowest first).
  wanted: RefCell<HashMap<TileId, f32>>,
  coming: RefCell<HashSet<TileId>>,
  /// Until when (ms) not to ask again for tiles that couldn't be had.
  failed: RefCell<HashMap<TileId, f64>>,
  /// All that have ever come in, still here or not.
  seen: RefCell<HashSet<TileId>>,
  /// Why the last one couldn't be had.
  error: RefCell<Option<String>>,
}

thread_local! {
  static SHARED: std::cell::OnceCell<Rc<Broker>> = const { std::cell::OnceCell::new() };
}

impl Broker {
  /// How long (ms) to do without a tile that couldn't be had.
  const RETRY: f64 = 15_000.;

  pub fn new(tiles: Rc<Tiles>, source: Box<dyn TileSource>) -> Self {
    Self {
      tiles,
      source: RefCell::new(source),
      wanted: RefCell::default(),
      coming: RefCell::default(),
      failed: RefCell::default(),
      seen: RefCell::default(),
      error: RefCell::default(),
    }
  }

  /// This thread's, for [`Tiles::shared`].
  pub fn shared() -> Rc<Self> {
    SHARED.with(|shared| shared.get_or_init(|| Rc::new(Self::new(Tiles::shared(), source()))).clone())
  }

  /// Whether the coarsest level is here, without which nothing is built: asks for it if
  /// not.
  pub fn started(&self) -> bool {
    if self.tiles.ready() {
      return true;
    }
    let mut wanted = self.wanted.borrow_mut();
    wanted.extend(TileId::coarsest().filter(|id| !self.tiles.has(*id)).map(|id| (id, f32::NEG_INFINITY)));
    false
  }

  /// Whether what `needs` those tiles can be built now. Asks for those that aren't here,
  /// the lowest `priority` first.
  pub fn ready(&self, needs: &[TileId], priority: f32) -> bool {
    if !self.started() {
      return false;
    }
    let mut ready = true;
    for &id in needs {
      // Asking also keeps those already here from making room for others.
      if self.tiles.has(id) {
        self.tiles.get(id);
      } else if !self.failed.borrow().contains_key(&id) {
        ready = false;
        let mut wanted = self.wanted.borrow_mut();
        let soonest = wanted.entry(id).or_insert(priority);
        *soonest = soonest.min(priority);
      }
    }
    ready
  }

  /// Whether something built without `tiles` could be built better now.
  pub fn better(&self, tiles: &[TileId]) -> bool {
    let seen = self.seen.borrow();
    tiles.iter().any(|id| seen.contains(id))
  }

  /// How many of `tiles` have ever come in.
  pub fn arrived(&self, tiles: &[TileId]) -> usize {
    let seen = self.seen.borrow();
    tiles.iter().filter(|id| seen.contains(id)).count()
  }

  /// Those of `tiles` that aren't here.
  pub fn lacking(&self, tiles: &[TileId]) -> Vec<TileId> {
    tiles.iter().copied().filter(|id| !self.tiles.has(*id)).collect()
  }

  /// Why the coarsest level isn't here, if it couldn't be had.
  pub fn error(&self) -> Option<String> {
    if self.tiles.ready() { None } else { self.error.borrow().clone() }
  }

  /// Takes in what has come at time `now` (ms), and sends for what was asked for since
  /// the last call. Returns the tiles that came in.
  pub fn update(&self, now: f64) -> Vec<TileId> {
    let mut source = self.source.borrow_mut();
    let mut arrived = Vec::new();
    for (id, arrival) in source.poll() {
      self.coming.borrow_mut().remove(&id);
      match arrival {
        Arrival::Tile(samples) => {
          self.tiles.insert(id, samples);
          self.seen.borrow_mut().insert(id);
          arrived.push(id);
        }
        Arrival::Dropped => {}
        Arrival::Failed(why) => {
          self.failed.borrow_mut().insert(id, now + Self::RETRY);
          *self.error.borrow_mut() = Some(why);
        }
      }
    }
    self.failed.borrow_mut().retain(|_, until| *until > now);
    let mut wanted: Vec<_> = self.wanted.take().into_iter().collect();
    wanted.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let (mut coming, failed) = (self.coming.borrow_mut(), self.failed.borrow());
    for (id, _) in wanted {
      if source.room() == 0 {
        break;
      }
      if !failed.contains_key(&id) && !self.tiles.has(id) && coming.insert(id) {
        source.request(id);
      }
    }
    arrived
  }
}

/// The height files in the repository, read as they're asked for: for tests and tools,
/// which have no browser to fetch with.
pub(super) struct Disk {
  files: Vec<(std::fs::File, FaceIndex)>,
  /// Requests to answer in the next [`TileSource::poll`].
  asked: Vec<TileId>,
}

impl Disk {
  /// `None` in the browser, and if the files aren't there.
  pub fn open() -> Option<Self> {
    if cfg!(target_arch = "wasm32") {
      return None;
    }
    use std::io::Read;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("img/earth");
    let files = FaceIndex::FILES.iter().enumerate().map(|(face, name)| {
      let mut file = std::fs::File::open(dir.join(name)).ok()?;
      let mut start = vec![0; FaceIndex::BYTES];
      file.read_exact(&mut start).ok()?;
      Some((file, FaceIndex::parse(&start, face as u8).ok()?))
    });
    Some(Self { files: files.collect::<Option<_>>()?, asked: Vec::new() })
  }

  pub fn read(&self, id: TileId) -> Result<Vec<u16>, String> {
    use std::io::{Read, Seek, SeekFrom};
    let (mut file, index) = (&self.files[id.face as usize].0, &self.files[id.face as usize].1);
    let (start, length) = index.slice(id);
    let mut bytes = vec![0; length as usize];
    file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut bytes)).map_err(|e| e.to_string())?;
    super::earth::decode(&bytes)
  }
}

impl TileSource for Disk {
  fn room(&self) -> usize {
    8
  }

  fn request(&mut self, id: TileId) {
    self.asked.push(id);
  }

  fn poll(&mut self) -> Vec<(TileId, Arrival)> {
    let asked = std::mem::take(&mut self.asked);
    let read = |id| self.read(id).map_or_else(Arrival::Failed, |samples| Arrival::Tile(samples.into()));
    asked.into_iter().map(|id| (id, read(id))).collect()
  }
}

/// Has nothing.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Nowhere(Vec<TileId>);

impl TileSource for Nowhere {
  fn room(&self) -> usize {
    8
  }

  fn request(&mut self, id: TileId) {
    self.0.push(id);
  }

  fn poll(&mut self) -> Vec<(TileId, Arrival)> {
    let none = |id| (id, Arrival::Failed("no height files in img/earth".into()));
    std::mem::take(&mut self.0).into_iter().map(none).collect()
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn source() -> Box<dyn TileSource> {
  Disk::open().map_or_else(|| Box::new(Nowhere(Vec::new())) as Box<dyn TileSource>, |disk| Box::new(disk))
}

#[cfg(target_arch = "wasm32")]
fn source() -> Box<dyn TileSource> {
  Box::new(web::Web::new())
}

#[cfg(target_arch = "wasm32")]
pub(super) use web::fetch_tile;

/// Tiles fetched from the server.
#[cfg(target_arch = "wasm32")]
mod web {
  use js_sys::{Function, Object, Promise, Reflect, Uint8Array};
  use wasm_bindgen::{JsCast, JsValue};
  use wasm_bindgen_futures::{spawn_local, JsFuture};
  use web_sys::Response;

  use super::super::earth::decode;
  use super::super::jobs::LeafWorkers;
  use super::*;

  /// The index of each file, or why it couldn't be read.
  type Indexes = Rc<RefCell<HashMap<u8, Result<FaceIndex, String>>>>;

  /// Fetches tiles in the workers, which also decode them there. Without any it fetches
  /// them itself, and decodes at most one a frame: that takes about as long as a frame.
  pub(super) struct Web {
    indexes: Indexes,
    /// Files whose index is being read.
    reading: HashSet<u8>,
    /// Requests waiting for the index of their file.
    waiting: Vec<TileId>,
    /// Fetched without a worker, still to be decoded.
    fetched: Rc<RefCell<Vec<(TileId, Result<Vec<u8>, String>)>>>,
    /// Requests sent to the server from here.
    fetching: usize,
  }

  /// Tiles on their way at once, for each worker and without any.
  const PER_WORKER: usize = 2;
  const ALONE: usize = 4;

  impl Web {
    pub fn new() -> Self {
      Self { indexes: Rc::default(), reading: HashSet::new(), waiting: Vec::new(), fetched: Rc::default(), fetching: 0 }
    }

    fn workers() -> Option<Rc<LeafWorkers>> {
      LeafWorkers::shared().filter(|workers| workers.alive())
    }

    fn send(&mut self, id: TileId, (start, length): (u64, u32)) {
      let url = file_url(id.face);
      if let Some(workers) = Self::workers() {
        return workers.send_fetch(id, &url, start, length);
      }
      self.fetching += 1;
      let fetched = self.fetched.clone();
      spawn_local(async move {
        let bytes = fetch_range(&url, start, length).await;
        fetched.borrow_mut().push((id, bytes));
      });
    }
  }

  impl TileSource for Web {
    fn room(&self) -> usize {
      let (most, busy) = match Self::workers() {
        Some(workers) => (PER_WORKER * workers.count(), workers.fetching()),
        None => (ALONE, self.fetching),
      };
      most.saturating_sub(busy + self.waiting.len())
    }

    fn request(&mut self, id: TileId) {
      let known = self.indexes.borrow().get(&id.face).map(|index| index.as_ref().map(|index| index.slice(id)).ok());
      match known {
        Some(Some(slice)) => self.send(id, slice),
        _ => {
          self.waiting.push(id);
          if self.reading.insert(id.face) {
            self.indexes.borrow_mut().remove(&id.face);
            let indexes = self.indexes.clone();
            spawn_local(async move {
              let start = fetch_range(&file_url(id.face), 0, FaceIndex::BYTES as u32).await;
              let index = start.and_then(|bytes| FaceIndex::parse(&bytes, id.face));
              indexes.borrow_mut().insert(id.face, index);
            });
          }
        }
      }
    }

    fn poll(&mut self) -> Vec<(TileId, Arrival)> {
      let mut arrived = Vec::new();
      for id in std::mem::take(&mut self.waiting) {
        let index = self.indexes.borrow().get(&id.face).map(|index| index.as_ref().map(|i| i.slice(id)).map_err(Clone::clone));
        match index {
          None => self.waiting.push(id),
          Some(Ok(slice)) => {
            self.reading.remove(&id.face);
            self.send(id, slice);
          }
          Some(Err(why)) => {
            self.reading.remove(&id.face);
            arrived.push((id, Arrival::Failed(why)));
          }
        }
      }
      if let Some(workers) = LeafWorkers::shared() {
        arrived.extend(workers.take_tiles());
      }
      let next = self.fetched.borrow_mut().pop();
      if let Some((id, bytes)) = next {
        self.fetching -= 1;
        let tile = bytes.and_then(|bytes| decode(&bytes));
        arrived.push((id, tile.map_or_else(Arrival::Failed, |samples| Arrival::Tile(samples.into()))));
      }
      arrived
    }
  }

  /// Full address of the file of `face`: a worker's own is in another place.
  fn file_url(face: u8) -> String {
    let path = format!("img/earth/{}", FaceIndex::FILES[face as usize]);
    let base = Reflect::get(&gloo_utils::document(), &"baseURI".into()).ok().and_then(|base| base.as_string());
    base.and_then(|base| Some(web_sys::Url::new_with_base(&path, &base).ok()?.href())).unwrap_or(path)
  }

  /// Fetches a tile and decodes it, in a worker.
  pub async fn fetch_tile(url: &str, start: u64, length: u32) -> Result<Vec<u16>, String> {
    decode(&fetch_range(url, start, length).await?)
  }

  /// `length` bytes of the file at `url` from byte `start` on.
  async fn fetch_range(url: &str, start: u64, length: u32) -> Result<Vec<u8>, String> {
    let said = |e: JsValue| String::from(js_sys::Error::from(e).message());
    let set = |of: &Object, key: &str, value: &JsValue| Reflect::set(of, &key.into(), value).map(|_| ());
    let start_fetch = || {
      let (options, headers) = (Object::new(), Object::new());
      set(&headers, "Range", &format!("bytes={start}-{}", start + length as u64 - 1).into())?;
      set(&options, "headers", &headers)?;
      // Workers have no `window`.
      let global = js_sys::global();
      let fetch = Reflect::get(&global, &"fetch".into())?.dyn_into::<Function>()?;
      fetch.call2(&global, &url.into(), &options)?.dyn_into::<Promise>()
    };
    let response: Response = JsFuture::from(start_fetch().map_err(said)?).await.map_err(said)?.unchecked_into();
    if response.status() != 206 {
      // A server that sends the whole file (200) would have us load 40 MB for each tile.
      if let Some(body) = response.body() {
        let _ = body.cancel();
      }
      return Err(match response.status() {
        200 => "the server can't send parts of files".into(),
        status => format!("the server answered {status} for {url}"),
      });
    }
    let buffer = JsFuture::from(response.array_buffer().map_err(said)?).await.map_err(said)?;
    let bytes = Uint8Array::new(&buffer).to_vec();
    if bytes.len() == length as usize { Ok(bytes) } else { Err(format!("{} bytes instead of {length}", bytes.len())) }
  }
}

#[cfg(test)]
pub(super) mod tests {
  use super::*;

  /// A source whose tiles are all one height, and come when they're let go.
  #[derive(Clone, Default)]
  pub struct Slow(Rc<RefCell<SlowState>>);

  #[derive(Default)]
  struct SlowState {
    asked: Vec<TileId>,
    letting_go: Vec<(TileId, Option<u16>)>,
    lost: Vec<TileId>,
  }

  impl Slow {
    /// Sends the tiles asked for that `which` picks, all samples `sample` (`None` fails).
    pub fn let_go(&self, sample: Option<u16>, which: impl Fn(&TileId) -> bool) {
      let mut state = self.0.borrow_mut();
      let (go, stay) = std::mem::take(&mut state.asked).into_iter().partition(which);
      state.asked = stay;
      state.letting_go.extend::<Vec<_>>(Vec::from_iter(go).into_iter().map(|id: TileId| (id, sample)).collect());
    }

    pub fn asked(&self) -> Vec<TileId> {
      self.0.borrow().asked.clone()
    }

    /// Loses all that's asked for, as a dying worker does.
    fn lose(&self) {
      let mut state = self.0.borrow_mut();
      let asked = std::mem::take(&mut state.asked);
      state.lost.extend(asked);
    }
  }

  impl TileSource for Slow {
    fn room(&self) -> usize {
      8usize.saturating_sub(self.0.borrow().asked.len())
    }

    fn request(&mut self, id: TileId) {
      self.0.borrow_mut().asked.push(id);
    }

    fn poll(&mut self) -> Vec<(TileId, Arrival)> {
      let mut state = self.0.borrow_mut();
      let lost: Vec<_> = state.lost.drain(..).map(|id| (id, Arrival::Dropped)).collect();
      let tile = |sample: Option<u16>| {
        sample.map_or(Arrival::Failed("offline".into()), |s| Arrival::Tile(vec![s; Tiles::SIDE * Tiles::SIDE].into()))
      };
      lost.into_iter().chain(state.letting_go.drain(..).map(|(id, sample)| (id, tile(sample)))).collect()
    }
  }

  #[test]
  fn patches_wait_for_their_tiles_and_are_built_again_if_they_couldnt() {
    use super::super::{
      earth::TerrainSource, Geometry, IcoSphere, LeafBuilds, LeafJob, LodParams, PackedLeaf, PlanetParams, QuadNode,
      QuadtreeLayer, TerrainSampler,
    };
    use crate::renderer::Floats;
    // This thread's tiles come from here, not from the disk.
    let (slow, tiles) = (Slow::default(), Tiles::empty_shared());
    let broker = Rc::new(Broker::new(tiles.clone(), Box::new(slow.clone())));
    assert!(SHARED.with(|shared| shared.set(broker.clone())).is_ok());

    let mut params = PlanetParams::default();
    params.terrain.source = TerrainSource::RealEarth;
    params.terrain.earth.micro_detail = 0.;
    let land = super::super::Planet::terrain_sampler(&params.terrain, &params.climate, Default::default());
    let mut node: QuadNode = QuadtreeLayer::<TerrainSampler>::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &land).remove(0);
    for _ in 0..9 {
      let [child, ..] = *node.make_children(&land);
      node = child;
    }
    let config = super::super::Planet::terrain_config(
      &params.terrain,
      super::super::generate_albedo_map(8, &params.terrain.albedo_noise, 0.3),
      LodParams::default(),
      false,
      Default::default(),
    );
    let mut builds = LeafBuilds::new(None);
    let job = LeafJob::new(&node, &config);
    // How high (m) the patch is, from its first vertex.
    let height = |leaf: &PackedLeaf| {
      let Floats::Rust(v) = &leaf.vertices else { unreachable!() };
      let at = nalgebra::Vector3::from(leaf.origin) + nalgebra::Vector3::new(v[0], v[1], v[2]).cast::<f64>();
      at.norm() - super::super::Planet::RADIUS as f64
    };
    let real = |sample: f64| (sample * 4. - 12_000.) * 0.035;

    // Nothing is built before the coarsest level is here.
    assert!(!builds.has_tiles(node.key, &job, 1., &land));
    broker.update(0.);
    slow.let_go(Some(3_100), |id| id.level == 0);
    broker.update(1.);
    // Then it waits for its own tiles.
    assert!(!builds.has_tiles(node.key, &job, 1., &land));
    // One that can't wait is built from the coarsest, and knows what it was built without.
    let rough = job.build(&land);
    assert!((height(&rough) - real(3_100.)).abs() < 0.1, "{}", height(&rough));
    assert!(!rough.short_of.is_empty() && !broker.better(&rough.short_of));
    // They come late: it can be built better, and is then whole.
    while !builds.has_tiles(node.key, &job, 1., &land) {
      broker.update(2.);
      slow.let_go(Some(3_200), |_| true);
      broker.update(3.);
    }
    assert!(broker.better(&rough.short_of));
    node.short_of = rough.short_of;
    let again = LeafJob::new(&node, &config);
    assert!(again.needs(land.earth.as_ref().unwrap()).len() > job.needs(land.earth.as_ref().unwrap()).len());
    let fine = again.build(&land);
    assert!((height(&fine) - real(3_200.)).abs() < 0.1 && fine.short_of.is_empty(), "{:?}", fine.short_of);

    // Offline, another patch is built from what there is, and again once it's back.
    let mut far = QuadtreeLayer::<TerrainSampler>::build_roots(&Geometry::from_genmesh(&IcoSphere::new()), &land).pop().unwrap();
    for _ in 0..6 {
      let [.., child] = *far.make_children(&land);
      far = child;
    }
    let job = LeafJob::new(&far, &config);
    while !builds.has_tiles(far.key, &job, 1., &land) {
      broker.update(4.);
      slow.let_go(None, |_| true);
      broker.update(5.);
    }
    let rough = job.build(&land);
    assert!(!rough.short_of.is_empty() && !broker.better(&rough.short_of));
    let later = 5. + Broker::RETRY + 1.;
    broker.update(later);
    assert!(!broker.ready(&rough.short_of, 1.));
    broker.update(later);
    slow.let_go(Some(3_300), |_| true);
    broker.update(later);
    assert!(broker.better(&rough.short_of));

    // A resample forgets what was wanted, so nothing of it is fetched any more.
    builds.reset();
    broker.update(later);
    assert!(slow.asked().is_empty() && builds.needs.is_empty());
  }

  #[test]
  fn tiles_come_nearest_first_and_only_while_theyre_wanted() {
    let slow = Slow::default();
    let broker = Broker::new(Rc::new(Tiles::new(4)), Box::new(slow.clone()));
    let [near, far, failing] = [3, 9, 12].map(|x| TileId { face: 0, level: 4, x, y: 1 });
    // The coarsest level first, whatever else is wanted.
    assert!(!broker.ready(&[near], 0.));
    broker.update(0.);
    assert!(slow.asked().iter().all(|id| id.level == 0) && slow.asked().len() == 6);
    // A worker dies with them: they're asked for again.
    slow.lose();
    broker.update(1.);
    assert!(!broker.started());
    broker.update(2.);
    assert_eq!(slow.asked().len(), 6);
    slow.let_go(Some(3_100), |_| true);
    assert_eq!(broker.update(3.).len(), 6);
    assert!(broker.started());

    // Nothing is fetched twice, and the nearest is fetched first.
    assert!(!broker.ready(&[far], 5.) && !broker.ready(&[far, near], 1.) && !broker.better(&[near]));
    broker.update(4.);
    broker.ready(&[near], 1.);
    broker.update(5.);
    assert_eq!(slow.asked(), [near, far]);
    slow.let_go(Some(3_200), |id| *id == near);
    broker.update(6.);
    assert!(broker.ready(&[near], 1.) && !broker.ready(&[near, far], 1.));
    assert!(broker.better(&[far, near]) && !broker.better(&[far]));

    // Without a tile that can't be had the ground is built all the same, until it's tried
    // again.
    broker.ready(&[failing], 0.);
    broker.update(7.);
    slow.let_go(None, |id| *id == failing);
    broker.update(8.);
    assert!(broker.ready(&[near, failing], 1.) && !broker.better(&[failing]));
    broker.update(8. + Broker::RETRY + 1.);
    assert!(!broker.ready(&[failing], 1.));
    broker.update(8. + Broker::RETRY + 2.);
    assert!(slow.asked().contains(&failing));

    // The camera moves on: what nobody asks for any more isn't fetched.
    let before = slow.asked().len();
    broker.ready(&[TileId { face: 2, level: 1, x: 0, y: 0 }], 0.);
    broker.update(20_000.);
    broker.update(20_001.);
    assert_eq!(slow.asked().len(), before + 1);
    // And those used longest ago make room.
    for x in 0..8 {
      broker.tiles.insert(TileId { face: 5, level: 4, x, y: 0 }, vec![0; Tiles::SIDE * Tiles::SIDE].into());
    }
    assert!(!broker.tiles.has(near) && broker.tiles.ready());
  }
}
