//! Media files that arrive by parts: what a player reads, what the network brings, what stays.

use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::Path,
    time::{Duration, Instant},
};

use cranpose_services::{
    MediaByteSource, MediaCache, MediaDemand, MediaItem, ProgressiveMedia, WrongPartLength,
};

const PART: u64 = 1024;
const FILM: &str = "https://example.com/film.mp4";
const NOW: Duration = Duration::ZERO;

fn film(size: u64) -> Vec<u8> {
    (0..size).map(|at| (at * 31 % 251) as u8).collect()
}

fn index(offset: u64) -> usize {
    usize::try_from(offset).expect("an offset in memory")
}

/// A network that has the film and notes which parts it brought.
struct Network {
    film: Vec<u8>,
    demand: MediaDemand,
    brought: Vec<u64>,
}

impl Network {
    fn of(media: &ProgressiveMedia) -> Self {
        Self {
            film: film(media.size()),
            demand: media.take_demand().expect("nobody else brings the parts"),
            brought: Vec::new(),
        }
    }

    fn bring(&mut self, part: u64) {
        let start = index(part * PART);
        let end = index((part + 1) * PART).min(self.film.len());
        self.demand
            .deliver(part, self.film[start..end].to_vec())
            .expect("a part of the right length");
        self.brought.push(part);
    }

    fn bring_next(&mut self) -> Option<u64> {
        let part = self.demand.next_part(|_| false)?;
        self.bring(part);
        Some(part)
    }

    fn bring_all(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.demand.size().is_some() && Instant::now() < deadline {
            if self.bring_next().is_none() {
                std::thread::yield_now();
                if self.demand.next_part(|_| false).is_none() {
                    return;
                }
            }
        }
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        std::thread::yield_now();
    }
}

fn read(media: &ProgressiveMedia, offset: u64, len: usize) -> Vec<u8> {
    let mut out = vec![0; len];
    let mut filled = 0;
    while filled < len {
        let at = offset + filled as u64;
        let got = media
            .read_at(at, &mut out[filled..], NOW)
            .expect("bytes that are here");
        assert_ne!(got, 0, "the file ends at {at}");
        filled += got;
    }
    out
}

fn is_missing(media: &ProgressiveMedia, offset: u64) -> bool {
    let answer = media.read_at(offset, &mut [0; 16], NOW);
    answer.is_err_and(|error| error.kind() == ErrorKind::TimedOut)
}

fn cache(directory: &Path) -> MediaCache {
    MediaCache::open(directory, 1 << 30).expect("a cache")
}

fn files(directory: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(directory).expect("the directory");
    entries
        .map(|entry| {
            entry
                .expect("a file")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

/// The parts that a file with gaps has on the disk. Its index has sixteen bytes and four for each
/// part.
fn saved_parts(directory: &Path) -> u64 {
    let index = files(directory)
        .into_iter()
        .find(|name| name.ends_with(".index"));
    let len =
        index.map(|name| std::fs::metadata(directory.join(name)).map_or(0, |file| file.len()));
    len.map_or(0, |len| len.saturating_sub(16) / 4)
}

#[test]
fn a_player_gets_the_parts_at_its_place_before_the_rest_of_a_download() {
    let directory = tempfile::tempdir().expect("a directory");
    let media = cache(directory.path()).open_media(FILM, 40_000 * PART, PART);
    let mut network = Network::of(&media);
    assert_eq!(
        network.demand.next_part(|_| false),
        None,
        "nobody reads yet"
    );

    let _download = media.download();
    assert_eq!(network.demand.next_part(|_| false), Some(0));
    assert_eq!(network.demand.next_part(|part| part < 3), Some(3));

    assert!(is_missing(&media, 30_000 * PART + 5));
    assert_eq!(network.bring_next(), Some(30_000));
    assert_eq!(
        read(&media, 30_000 * PART + 5, 100),
        film(30_001 * PART)[30_000 * 1024 + 5..][..100]
    );
    assert_eq!(network.bring_next(), Some(30_001), "the player reads on");
}

#[test]
fn a_reader_waits_for_its_part() {
    let directory = tempfile::tempdir().expect("a directory");
    let media = cache(directory.path()).open_media(FILM, 4 * PART + 7, PART);
    let network = Network::of(&media);
    let reader = std::thread::spawn({
        let media = media.clone();
        move || {
            let mut out = [0; 4096];
            let got = media.read_at(4 * PART, &mut out, Duration::from_secs(20));
            out[..got.expect("the last part")].to_vec()
        }
    });
    let mut network = network;
    until("the wish of the reader", || {
        network.demand.next_part(|_| false) == Some(4)
    });
    network.bring(4);
    assert_eq!(
        reader.join().expect("the reader"),
        film(4 * PART + 7)[4 * 1024..]
    );
    assert_eq!(
        media
            .read_at(4 * PART + 7, &mut [0; 8], NOW)
            .expect("the end"),
        0
    );
}

#[test]
fn a_download_after_a_playback_brings_only_what_is_missing() {
    let directory = tempfile::tempdir().expect("a directory");
    let size = 3000 * PART + 100;
    let mut brought = Vec::new();
    {
        let media = cache(directory.path()).open_media(FILM, size, PART);
        let mut network = Network::of(&media);
        for offset in [0, 2990 * PART, 1500 * PART] {
            assert!(is_missing(&media, offset));
            for _ in 0..20 {
                network.bring_next().expect("a part ahead of the player");
            }
        }
        brought.append(&mut network.brought);
    }
    // The app starts again.
    until("the last write", || {
        saved_parts(directory.path()) == brought.len() as u64
    });
    let again = cache(directory.path());
    assert!(!again.contains(FILM), "a file with gaps is not there yet");
    assert_eq!(
        again.stored_bytes(FILM),
        Some(brought.iter().map(|&i| PART.min(size - i * PART)).sum())
    );
    let media = again.open_media(FILM, size, PART);
    assert_eq!(
        read(&media, 1500 * PART, 5000),
        film(size)[1500 * 1024..][..5000]
    );
    let download = media.download();
    let mut network = Network::of(download.media());
    network.bring_all();
    until("the whole file", || media.is_whole());

    brought.append(&mut network.brought);
    let different: BTreeSet<_> = brought.iter().copied().collect();
    assert_eq!(different.len(), brought.len(), "a part came twice");
    assert_eq!(different.len() as u64, size.div_ceil(PART));
    let path = media.path().expect("the whole file");
    assert_eq!(std::fs::read(path).expect("the file"), film(size));
    assert!(again.contains(FILM));
    let resolved = again.resolve_media_item(&MediaItem::new(FILM));
    assert!(resolved.uri.starts_with("file://"), "{}", resolved.uri);
}

#[test]
fn a_player_and_a_download_share_one_file() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let player = cache.open_media(FILM, 100 * PART, PART);
    let saver = cache.open_media(FILM, 100 * PART, PART);
    assert_eq!(player, saver);
    let mut network = Network::of(&player);
    assert!(saver.take_demand().is_none(), "one owner brings the parts");
    assert!(is_missing(&player, 0));
    network.bring_next();
    assert_eq!(read(&saver, 0, 1024), film(PART));
    assert_eq!(saver.loaded_bytes(), PART);

    drop(network);
    assert!(saver.take_demand().is_some(), "the next owner goes on");
}

#[test]
fn a_dropped_download_pauses_and_its_parts_stay() {
    let directory = tempfile::tempdir().expect("a directory");
    let media = cache(directory.path()).open_media(FILM, 100 * PART, PART);
    let mut network = Network::of(&media);
    let download = media.download();
    for _ in 0..30 {
        network.bring_next().expect("a part of the download");
    }
    drop(download);
    assert_eq!(network.demand.next_part(|_| false), None);
    assert_eq!(media.loaded_bytes(), 30 * PART);
    let _again = media.download();
    assert_eq!(network.demand.next_part(|_| false), Some(30));
}

#[test]
fn a_film_over_the_limit_plays_and_a_download_of_it_stays_whole() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = MediaCache::open(directory.path(), 10 * PART).expect("a cache");
    cache
        .put_bytes("https://example.com/old.mp3", &[1; 4096])
        .expect("an old file");
    let media = cache.open_media(FILM, 64 * PART, PART);
    let mut network = Network::of(&media);
    for part in 0..64 {
        // The reader stands at this part now.
        is_missing(&media, part * PART);
        while network.bring_next().is_some() {}
        assert_eq!(
            read(&media, part * PART, 1024),
            film(64 * PART)[index(part * PART)..][..1024]
        );
    }
    until("the disk takes ten parts", || {
        cache.stats().total_bytes == 10 * PART
    });
    assert!(
        !cache.contains("https://example.com/old.mp3"),
        "the old file made room"
    );

    let _download = media.download();
    network.bring_all();
    until("the whole film", || media.is_whole());
    assert_eq!(
        std::fs::read(media.path().expect("a file")).expect("bytes"),
        film(64 * PART)
    );

    // Nobody holds the film now, so the next file takes its place.
    let song = "https://example.com/song.mp3";
    drop((_download, media, network));
    until("the film goes away", || {
        cache.put_bytes(song, &[2; 1024]).expect("a small file");
        !cache.contains(FILM)
    });
    assert_eq!(files(directory.path()).len(), 1);
}

#[test]
fn a_failure_ends_the_wait_and_the_next_owner_tries_again() {
    let directory = tempfile::tempdir().expect("a directory");
    let media = cache(directory.path()).open_media(FILM, 100 * PART, PART);
    let mut network = Network::of(&media);
    assert!(is_missing(&media, 0));
    network.bring_next();
    network.demand.fail("the server is gone");
    assert!(!network.demand.is_open());
    assert_eq!(
        read(&media, 0, 1024),
        film(PART),
        "the parts that came stay readable"
    );
    let error = media.read_at(50 * PART, &mut [0; 16], Duration::from_secs(20));
    assert_eq!(
        error.expect_err("a failure").to_string(),
        "the server is gone"
    );
    assert_eq!(media.failure().as_deref(), Some("the server is gone"));

    drop(network);
    let network = Network::of(&media);
    assert_eq!(media.failure(), None);
    assert!(is_missing(&media, 50 * PART));
    assert_eq!(network.demand.next_part(|_| false), Some(50));
    assert_eq!(
        network.demand.deliver(50, vec![0; 3]),
        Err(WrongPartLength {
            expected: PART,
            got: 3
        })
    );
}

#[test]
fn a_file_that_lost_its_end_brings_the_lost_parts_again() {
    let directory = tempfile::tempdir().expect("a directory");
    {
        let media = cache(directory.path()).open_media(FILM, 100 * PART, PART);
        let mut network = Network::of(&media);
        let _download = media.download();
        for _ in 0..40 {
            network.bring_next();
        }
    }
    until("forty parts on the disk", || {
        saved_parts(directory.path()) == 40
    });
    let data = files(directory.path())
        .into_iter()
        .find(|name| name.ends_with(".cache"));
    let data = directory.path().join(data.expect("the bytes of the film"));
    let file = std::fs::File::options()
        .write(true)
        .open(&data)
        .expect("the file");
    file.set_len(20 * PART + 5).expect("a shorter file");

    let media = cache(directory.path()).open_media(FILM, 100 * PART, PART);
    assert_eq!(media.loaded_bytes(), 20 * PART);
    let _download = media.download();
    let mut network = Network::of(&media);
    network.bring_all();
    until("the whole film", || media.is_whole());
    assert_eq!(std::fs::read(&data).expect("the film"), film(100 * PART));
}

#[test]
fn a_finished_reader_requests_no_tail_after_clear_until_it_seeks() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let size = 3 * PART + 5;
    let bytes = film(size);
    cache.put_bytes(FILM, &bytes).expect("a cached film");
    let player = cache.open_media(FILM, size, PART);
    let network = Network::of(&player);
    let tail = 3 * PART;
    assert_eq!(read(&player, tail, 5), bytes[index(tail)..]);

    cache.clear();
    assert_eq!(network.demand.next_part(|_| false), None);
    assert!(is_missing(&player, 0));
    assert_eq!(network.demand.next_part(|_| false), Some(0));
    assert!(is_missing(&player, tail));
    assert_eq!(network.demand.next_part(|_| false), Some(3));
}

#[test]
fn a_cleared_cache_does_not_stop_a_player() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let media = cache.open_media(FILM, 100 * PART, PART);
    let mut network = Network::of(&media);
    assert!(is_missing(&media, 0));
    while network.bring_next().is_some() {}
    until("the parts reach the disk", || {
        cache.stats().total_bytes == media.loaded_bytes()
    });
    assert_eq!(cache.stored_bytes(FILM), Some(media.loaded_bytes()));
    cache.clear();
    assert_eq!(cache.stored_bytes(FILM), None);
    assert_eq!(files(directory.path()), Vec::<String>::new());
    assert_eq!(cache.stats().total_bytes, 0);
    assert!(is_missing(&media, 0));
    assert_eq!(network.bring_next(), Some(0));
    assert_eq!(read(&media, 0, 1024), film(PART));
}

#[test]
fn a_file_in_use_stays_one_item_after_its_cache_is_cleared() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let player = cache.open_media(FILM, 100 * PART, PART);
    let mut network = Network::of(&player);
    assert!(is_missing(&player, 0));
    while network.bring_next().is_some() {}
    until("the parts reach the disk", || {
        cache.stats().total_bytes == player.loaded_bytes()
    });

    for forget in [MediaCache::clear, |cache: &MediaCache| cache.remove(FILM)] {
        forget(&cache);
        assert_eq!(cache.stats().total_bytes, 0);
        let again = cache.open_media(FILM, 100 * PART, PART);
        assert!(again == player, "two items write one file");

        let _download = again.download();
        network.bring_all();
        until("the whole film", || cache.contains(FILM));
        assert_eq!(cache.stats().total_bytes, 100 * PART);
        let path = again.path().expect("a whole file");
        assert!(std::fs::read(path).expect("the film") == film(100 * PART));
    }
}

#[test]
fn a_cache_that_is_cleared_while_parts_arrive_gives_no_wrong_bytes() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let whole = film(100 * PART);
    for _ in 0..50 {
        let media = cache.open_media(FILM, 100 * PART, PART);
        let _download = media.download();
        let mut network = Network::of(&media);
        std::thread::scope(|scope| {
            let clearing = scope.spawn(|| {
                for _ in 0..20 {
                    std::thread::yield_now();
                    cache.clear();
                }
            });
            while !clearing.is_finished() || !media.is_whole() {
                if network.bring_next().is_none() {
                    std::thread::yield_now();
                }
                let mut out = [0; 100];
                if let Ok(len) = media.read_at(40 * PART, &mut out, NOW) {
                    assert_eq!(out[..len], whole[index(40 * PART)..][..len]);
                }
            }
        });
        assert_eq!(cache.stats().total_bytes, 100 * PART);
        assert!(cache.contains(FILM));
        let path = media.path().expect("a whole file");
        assert!(
            std::fs::read(path).expect("the film") == whole,
            "the file has holes"
        );
        cache.clear();
    }
}

#[test]
fn an_outstanding_save_cannot_keep_a_closed_player_requesting_parts() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let size = 128 * PART;
    let player = cache.open_media(FILM, size, PART);
    let other = cache.open_media(FILM, size, PART);
    let mut network = Network::of(&player);
    assert!(other.take_demand().is_none());
    let download = player.download();
    drop(player);
    assert!(is_missing(&other, 110 * PART));
    drop(other);
    assert!(network.demand.is_open());
    for part in 0..64 {
        network.bring(part);
    }
    drop(download);
    assert!(!network.demand.is_open());
    assert_eq!(network.demand.next_part(|_| false), None);
    assert_eq!(network.demand.size(), None);

    let reopened = cache.open_media(FILM, size, PART);
    let fresh = reopened
        .take_demand()
        .expect("new player owns the requests");
    assert_eq!(fresh.next_part(|_| false), None);
    network.demand.fail("old connection closed");
    drop(network);
    assert!(fresh.is_open());
    assert!(reopened.take_demand().is_none());
    assert!(is_missing(&reopened, 90 * PART));
    assert_eq!(fresh.next_part(|_| false), Some(90));
}

// The cache tells the producer of each part that it wrote, on a thread of its own.
#[test]
fn a_producer_that_still_hears_of_a_save_cannot_keep_a_closed_player() {
    let directory = tempfile::tempdir().expect("a directory");
    let cache = cache(directory.path());
    let player = cache.open_media(FILM, 128 * PART, PART);
    let mut network = Network::of(&player);
    let (entered, in_callback) = std::sync::mpsc::channel();
    let (leave, left) = std::sync::mpsc::channel::<()>();
    let first_call = std::sync::Mutex::new(Some(left));
    network.demand.on_change(move || {
        let first_call = first_call.lock().expect("the first call").take();
        if let Some(left) = first_call {
            entered.send(()).expect("the test waits");
            left.recv().expect("the test ends the call");
        }
    });
    network.bring(0);
    in_callback
        .recv_timeout(Duration::from_secs(20))
        .expect("the cache wrote the part");

    drop(player);
    assert!(!network.demand.is_open());
    let reopened = cache.open_media(FILM, 128 * PART, PART);
    assert!(
        reopened.take_demand().is_some(),
        "the next player has a producer of its own"
    );
    leave.send(()).expect("the cache waits");
}
