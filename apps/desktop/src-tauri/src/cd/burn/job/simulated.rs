//! A drive that isn't there, around the writer's [fake](crate::cd::burn::writer::fake).
//!
//! The job's tests burn on it, and so does a debug build: Developer → CD Burner in the menu bar
//! calls `set_fake_cd_drive` with whatever should go wrong. Release builds never contain it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use super::burner::{Burned, Burner};
use super::lock;
use crate::cd::burn::audio::layout::SECTORS_PER_SECOND;
use crate::cd::burn::writer::capabilities::DriveReport;
use crate::cd::burn::writer::error::{BurnError, BurnErrorCode};
use crate::cd::burn::writer::events::{BurnEvent, BurnPhase};
use crate::cd::burn::writer::fake::{FakeClock, FakeConfig, FakeDrive, Fault, Recording};
use crate::cd::burn::writer::{burn_with_clock, check_drive, BurnOptions, BurnPlan};
use crate::cd::platform::cd_text_packs::parse_cd_text_response;
use crate::cd::types::{
    CdDisc, CdDiscCdText, CdDiscState, CdDrive, CdTrack, CdTrackTitle, CdWriteCapabilities,
};

pub const DRIVE_ID: &str = "simulated-cd";
pub const DRIVE_NAME: &str = "Simulated CD Burner";
const SECTOR_BYTES: usize = 2352;

/// A burned disc, as a drive would read it.
#[derive(Default)]
struct Disc {
    /// Each track's length in sectors, and its audio.
    tracks: Vec<(u32, Vec<u8>)>,
    text: Option<CdDiscCdText>,
}

/// The drive, whatever is in it, and what goes wrong with it.
pub struct World {
    pub config: FakeConfig,
    pub loaded: bool,
    disc: Option<Disc>,
    /// A burn stopped partway, so nothing can use the disc.
    ruined: bool,
    /// What the drive is called after the next burn.
    pub returns_as: Option<String>,
    /// The user cancels as soon as this phase begins.
    pub cancel_at: Option<BurnPhase>,
    /// What else happens when this phase begins.
    pub on_phase: Option<(BurnPhase, Box<dyn FnOnce() + Send>)>,
    /// What happens while the names are read back, which then fails.
    pub on_read_text: Option<Box<dyn FnOnce() + Send>>,
    /// Reading back gives one wrong sample.
    pub damages_audio: bool,
    pub damages_titles: bool,
    /// The finished disc can't be read.
    pub unreadable: bool,
    /// Test and real burns the drive was asked for.
    pub burns: Vec<bool>,
    /// How many times faster than the drive would be it goes. None: no waiting at all.
    time_scale: Option<u32>,
    drive_id: String,
}

impl World {
    pub fn new(config: FakeConfig) -> Self {
        Self {
            config,
            loaded: true,
            disc: None,
            ruined: false,
            returns_as: None,
            cancel_at: None,
            on_phase: None,
            on_read_text: None,
            damages_audio: false,
            damages_titles: false,
            unreadable: false,
            burns: Vec::new(),
            time_scale: None,
            drive_id: DRIVE_ID.to_string(),
        }
    }

    /// The drive with its disc, burned ones included, as the writer meets it.
    fn drive(&self) -> FakeDrive {
        let mut config = self.config.clone();
        if !self.loaded {
            config.disc_status = None;
        } else if self.ruined {
            config.disc_status = Some(0x0D);
        } else if self.disc.is_some() {
            config.disc_status = Some(0x0E);
        }
        let mut drive = FakeDrive::new(config);
        if let Some(scale) = self.time_scale {
            drive.clock = FakeClock::scaled(scale);
        }
        drive
    }
}

pub struct SimulatedBurner {
    pub world: Arc<Mutex<World>>,
}

impl Burner for SimulatedBurner {
    fn drive_name(&mut self, _drive_id: &str) -> Option<String> {
        Some(DRIVE_NAME.to_string())
    }

    fn check(&mut self, drive_id: &str) -> Result<DriveReport, BurnError> {
        let world = lock(&self.world);
        if world.drive_id != drive_id {
            return Err(super::early_failure(
                BurnErrorCode::DriveGone,
                "The drive was disconnected.",
            ));
        }
        let mut drive = world.drive();
        drop(world);
        check_drive(&mut drive)
    }

    fn burn(
        &mut self,
        _drive_id: &str,
        plan: &BurnPlan,
        options: &BurnOptions,
        cancel: &AtomicBool,
        events: &mut dyn FnMut(BurnEvent),
    ) -> Burned {
        let mut world = lock(&self.world);
        world.burns.push(!options.test_burn);
        let cancel_at = world.cancel_at;
        let mut on_phase = world.on_phase.take();
        let mut drive = world.drive();
        drop(world);

        let clock = drive.clock.clone();
        let mut watched = |event: BurnEvent| {
            let cancelled = matches!(event, BurnEvent::Phase { phase } if Some(phase) == cancel_at);
            if cancelled {
                cancel.store(true, Ordering::Relaxed);
            }
            let begins = |at: &mut (BurnPhase, _)| matches!(event, BurnEvent::Phase { phase } if phase == at.0);
            let action = on_phase.take_if(begins);
            events(event);
            if let Some((_, act)) = action {
                act();
            }
        };
        let result = burn_with_clock(&mut drive, plan, options, cancel, &mut watched, &clock);

        let mut world = lock(&self.world);
        world.loaded = !drive.ejected;
        if drive.recording.closed && drive.recording.burned {
            world.disc = Some(finished_disc(&drive.recording));
        }
        world.ruined |= drive.recording.burned && !drive.recording.closed;
        if let Some(id) = world.returns_as.take() {
            world.drive_id = id;
        }
        let drive_id = world.loaded.then(|| world.drive_id.clone());
        #[cfg(not(test))]
        crate::cd::monitor::disc_rewritten(DRIVE_ID.to_string());
        Burned { result, drive_id }
    }

    fn find_disc(
        &mut self,
        _drive_id: &str,
        name: &str,
        _limit: Duration,
        _cancel: &AtomicBool,
    ) -> Option<String> {
        let world = lock(&self.world);
        (world.loaded && name == DRIVE_NAME).then(|| world.drive_id.clone())
    }

    fn read_disc(&mut self, drive_id: &str) -> Result<Option<CdDisc>, String> {
        disc_in(&lock(&self.world), drive_id)
    }

    fn read_text(&mut self, _drive_id: &str) -> Result<Option<CdDiscCdText>, String> {
        let action = lock(&self.world).on_read_text.take();
        if let Some(act) = action {
            act();
            return Err("Not ready yet".to_string());
        }
        Ok(text_in(&lock(&self.world)))
    }

    fn read_track(&mut self, _drive_id: &str, number: u32) -> Result<Vec<i16>, String> {
        let world = lock(&self.world);
        let track = world
            .disc
            .as_ref()
            .and_then(|disc| disc.tracks.get(number as usize - 1));
        let (_, audio) = track.ok_or("No such track")?;
        let mut samples: Vec<i16> = audio
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        if world.damages_audio {
            let middle = samples.len() / 2;
            samples[middle] ^= 1;
        }
        let time = Duration::from_secs(samples.len() as u64 / 2 / 44_100) / 24;
        let time_scale = world.time_scale;
        drop(world);
        if let Some(scale) = time_scale {
            std::thread::sleep(time / scale);
        }
        Ok(samples)
    }

    fn pause(&mut self, _time: Duration) {}
}

fn disc_in(world: &World, drive_id: &str) -> Result<Option<CdDisc>, String> {
    if !world.loaded || world.drive_id != drive_id {
        return Ok(None);
    }
    let blank = CdDisc {
        drive_id: drive_id.to_string(),
        state: CdDiscState::Blank,
        free_sectors: Some(world.config.capacity),
        rewritable: false,
        write_capabilities: Some(CdWriteCapabilities {
            session_at_once: world.config.session_at_once,
            cd_text: world.config.cd_text,
        }),
        disc_id: None,
        album: None,
        artist: None,
        tracks: Vec::new(),
    };
    if world.ruined {
        return Ok(Some(CdDisc {
            state: CdDiscState::Written,
            free_sectors: None,
            write_capabilities: None,
            ..blank
        }));
    }
    let Some(disc) = &world.disc else {
        return Ok(Some(blank));
    };
    if world.unreadable {
        return Err("Track info not ready yet".to_string());
    }
    let tracks = disc.tracks.iter().zip(1..);
    Ok(Some(CdDisc {
        state: CdDiscState::Audio,
        free_sectors: None,
        write_capabilities: None,
        tracks: tracks
            .map(|((sectors, _), number)| CdTrack {
                number,
                title: format!("Track {number}"),
                artist: None,
                // Two sectors short, as macOS states a burned track.
                duration_seconds: Some(f64::from(*sectors - 2) / f64::from(SECTORS_PER_SECOND)),
            })
            .collect(),
        ..blank
    }))
}

fn text_in(world: &World) -> Option<CdDiscCdText> {
    let mut text = world.disc.as_ref()?.text.clone()?;
    if world.damages_titles {
        if let Some(first) = text.track_titles.first_mut() {
            first.title.push('?');
        }
    }
    Some(text)
}

/// Reads the recording the way a drive reads a disc: by its table of contents.
fn finished_disc(recording: &Recording) -> Disc {
    if recording.cue.is_empty() {
        let starts: Vec<i32> = recording.tracks.iter().map(|track| track.start).collect();
        let tracks = recording.tracks.iter().enumerate().map(|(index, track)| {
            let own = track.audio.len() / SECTOR_BYTES;
            let sectors = starts
                .get(index + 1)
                .map_or(own as u32, |next| (next - track.start) as u32);
            let mut audio = track.audio.clone();
            audio.resize(sectors as usize * SECTOR_BYTES, 0);
            (sectors, audio)
        });
        return Disc {
            tracks: tracks.collect(),
            text: None,
        };
    }
    // Position entries for index 1 of every track, and the lead-out.
    let sector = |entry: &[u8; 8]| {
        (u32::from(entry[5]) * 60 + u32::from(entry[6])) * 75 + u32::from(entry[7])
    };
    let starts: Vec<u32> = recording
        .cue
        .iter()
        .filter(|entry| entry[0] & 0x0F == 1 && entry[1] != 0 && entry[2] == 1)
        .map(sector)
        .collect();
    let tracks = starts.windows(2).map(|pair| {
        let bytes = pair[0] as usize * SECTOR_BYTES..pair[1] as usize * SECTOR_BYTES;
        let audio = recording.audio.get(bytes).unwrap_or_default().to_vec();
        (pair[1] - pair[0], audio)
    });
    Disc {
        tracks: tracks.collect(),
        text: text_from_lead_in(&recording.lead_in),
    }
}

fn text_from_lead_in(lead_in: &[u8]) -> Option<CdDiscCdText> {
    // Six bits to a byte. The packs repeat until the lead-in is full, so take one round.
    let packs: Vec<u8> = lead_in
        .chunks_exact(4)
        .flat_map(|s| {
            let bits = s.iter().fold(0u32, |bits, s| bits << 6 | u32::from(*s));
            [(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]
        })
        .collect();
    let first = packs.get(..18)?;
    let round = packs
        .chunks_exact(18)
        .skip(1)
        .position(|pack| pack == first)?
        + 1;
    let packs = &packs[..round * 18];
    let mut response = (packs.len() as u16 + 2).to_be_bytes().to_vec();
    response.extend([0, 0]);
    response.extend(packs);
    let parsed = parse_cd_text_response(&response);
    let mut track_titles: Vec<CdTrackTitle> = parsed
        .track_titles
        .into_iter()
        .map(|(number, title)| CdTrackTitle { number, title })
        .collect();
    track_titles.sort_by_key(|track| track.number);
    Some(CdDiscCdText {
        drive_id: DRIVE_ID.to_string(),
        album: parsed.album,
        artist: parsed.artist,
        track_titles,
    })
}

/// The drive a developer build shows, once it has been plugged in.
static APP_WORLD: LazyLock<Mutex<Option<Arc<Mutex<World>>>>> = LazyLock::new(|| Mutex::new(None));

fn app_world() -> Option<Arc<Mutex<World>>> {
    lock(&APP_WORLD).clone()
}

#[cfg_attr(test, allow(dead_code))]
impl SimulatedBurner {
    /// Burns on the drive that the rest of the app sees.
    pub fn of_the_app() -> Self {
        let world = app_world().unwrap_or_else(|| {
            let mut unplugged = World::new(FakeConfig::default());
            unplugged.drive_id.clear();
            Arc::new(Mutex::new(unplugged))
        });
        Self { world }
    }
}

/// Plugs the drive in with a blank disc, or pulls it out. `traits` are listed in the match below.
#[cfg_attr(test, allow(dead_code))]
pub fn plug_in(traits: Option<Vec<String>>) -> Result<(), String> {
    use crate::cd::burn::writer::connection::SenseData;
    // The burn would go on with the old drive, and the screens would show the new one.
    if super::is_active() {
        return Err("Wait for the burn to end first.".to_string());
    }
    let world = match traits {
        None => None,
        Some(traits) => {
            let mut world = World::new(FakeConfig::default());
            world.time_scale = Some(1);
            let config = &mut world.config;
            for name in &traits {
                match name.as_str() {
                    "noCdText" => config.cd_text = false,
                    "trackAtOnceOnly" => (config.cd_text, config.session_at_once) = (false, false),
                    "cantBurn" => (config.track_at_once, config.session_at_once) = (false, false),
                    "noTestBurn" => config.test_burn = false,
                    "slow" => config.sectors_per_second = 600,
                    "fast" => world.time_scale = Some(10),
                    "shortDisc" => config.capacity = 95_000,
                    "ejectsAfterTest" => config.faults.push(Fault::BelievesTestBurn),
                    "refusesCueSheet" => config.faults.push(Fault::RejectCueSheet(1)),
                    "writeFails" => config
                        .faults
                        .push(Fault::WriteFailsAt(3_000, SenseData::new(3, 0x0C, 0x00))),
                    "dropsOut" => config.faults.push(Fault::DropOutAt(3_000)),
                    "stalls" => config
                        .faults
                        .push(Fault::HostStallAt(3_000, Duration::from_secs(4))),
                    "damagesAudio" => world.damages_audio = true,
                    "damagesTitles" => world.damages_titles = true,
                    "unreadable" => world.unreadable = true,
                    other => return Err(format!("Unknown trait: {other}")),
                }
            }
            Some(Arc::new(Mutex::new(world)))
        }
    };
    *lock(&APP_WORLD) = world;
    crate::cd::monitor::disc_rewritten(DRIVE_ID.to_string());
    Ok(())
}

/// Puts the disc the drive pushed out back in.
#[cfg_attr(test, allow(dead_code))]
pub fn insert_disc() {
    if let Some(world) = app_world() {
        lock(&world).loaded = true;
    }
    crate::cd::monitor::disc_rewritten(DRIVE_ID.to_string());
}

#[cfg_attr(test, allow(dead_code))]
pub fn drive() -> Option<CdDrive> {
    let has_disc = lock(&*app_world()?).loaded;
    Some(CdDrive {
        id: DRIVE_ID.to_string(),
        name: DRIVE_NAME.to_string(),
        has_disc,
    })
}

#[cfg_attr(test, allow(dead_code))]
pub fn has_disc() -> bool {
    app_world().is_some_and(|world| lock(&world).loaded)
}

#[cfg_attr(test, allow(dead_code))]
pub fn disc() -> Result<Option<CdDisc>, String> {
    app_world().map_or(Ok(None), |world| disc_in(&lock(&world), DRIVE_ID))
}

#[cfg_attr(test, allow(dead_code))]
pub fn text() -> Result<Option<CdDiscCdText>, String> {
    Ok(app_world().and_then(|world| text_in(&lock(&world))))
}

#[cfg_attr(test, allow(dead_code))]
pub fn eject() {
    if let Some(world) = app_world() {
        lock(&world).loaded = false;
    }
}
