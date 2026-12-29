//! The disc layout planner: where each track sits on a session-at-once audio CD.
//!
//! Positions are counted in sectors of the prepared PCM file, whose sector 0 is the
//! first sector of track 1's pregap. The Red Book address of a sector is its file
//! sector minus [`RED_BOOK_PREGAP_SECTORS`], so track 1 always starts at LBA 0.
//!
//! The PCM file is laid out as:
//!
//! - 2 s of silence (track 1's pregap),
//! - group 1's tracks, back to back with nothing added or dropped,
//! - for each later group, exactly 2 s of silence and then its tracks,
//! - silence up to the next whole sector, after the last group only.
//!
//! Earlier groups therefore end, and later groups start, part-way through a sector.
//! Each track's index 1 goes on the sector boundary nearest its first sample, at most
//! half a sector (1/150 s) away, so neither audio nor silence is moved to make it fit.

/// Stereo frames (one 16-bit sample per channel) in one CD sector: 2352 bytes, 1/75 s.
pub const FRAMES_PER_SECTOR: u64 = 588;
/// CD audio sample rate.
pub const CD_SAMPLE_RATE: u32 = 44_100;
/// Sectors per second of CD audio.
pub const SECTORS_PER_SECOND: u32 = 75;
/// The 2 s pregap before track 1 (Red Book) and the silence between groups.
pub const RED_BOOK_PREGAP_SECTORS: u32 = 2 * SECTORS_PER_SECOND;
/// [`RED_BOOK_PREGAP_SECTORS`] in frames.
pub const GROUP_GAP_FRAMES: u64 = RED_BOOK_PREGAP_SECTORS as u64 * FRAMES_PER_SECTOR;
/// Red Book allows at most 99 tracks on a disc.
pub const MAX_TRACKS: usize = 99;
/// Red Book's minimum track length: 4 s, pregap not included.
pub const MIN_TRACK_SECTORS: u32 = 4 * SECTORS_PER_SECOND;

/// One track as the planner sees it: its length after conversion to CD audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedTrack {
    /// Length in 44.1 kHz stereo frames.
    pub frames: u64,
    /// ISRC to write for the track, if it has one.
    pub isrc: Option<String>,
}

/// One track on the planned disc. All positions are in sectors of the PCM file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackLayout {
    /// Track number on the disc, from 1.
    pub number: u8,
    /// Sector of index 1, where the track starts playing.
    pub start_sector: u32,
    /// Sectors of pregap (index 0) just before `start_sector`.
    pub pregap_sectors: u32,
    /// Sectors from `start_sector` to the next track's pregap, or to the end of the disc.
    pub length_sectors: u32,
    pub isrc: Option<String>,
}

/// The whole disc: every track, and the length of the PCM file in sectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscLayout {
    pub tracks: Vec<TrackLayout>,
    /// Sectors in the PCM file, track 1's pregap included.
    pub total_sectors: u32,
}

impl DiscLayout {
    /// Length of the PCM file in stereo frames.
    pub fn total_frames(&self) -> u64 {
        u64::from(self.total_sectors) * FRAMES_PER_SECTOR
    }

    /// Length of the PCM file in bytes (16-bit little-endian stereo).
    pub fn total_bytes(&self) -> u64 {
        self.total_frames() * 4
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    NoTracks,
    EmptyGroup { group: usize },
    TooManyTracks { count: usize },
    TrackTooShort { track: u8, sectors: u32 },
    TooLong { sectors: u64 },
}

impl std::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoTracks => write!(f, "No tracks to burn"),
            Self::EmptyGroup { group } => write!(f, "Group {} has no tracks", group + 1),
            Self::TooManyTracks { count } => {
                write!(f, "{count} tracks is more than a CD holds ({MAX_TRACKS})")
            }
            Self::TrackTooShort { track, sectors } => write!(
                f,
                "Track {track} is {sectors} sectors long, shorter than the 4 s a CD track needs"
            ),
            Self::TooLong { sectors } => write!(f, "{sectors} sectors is too long for a CD"),
        }
    }
}

impl std::error::Error for LayoutError {}

/// Checks that groups of these sizes fit on a disc, before any audio is decoded.
pub fn check_group_sizes(sizes: &[usize]) -> Result<(), LayoutError> {
    if sizes.is_empty() {
        return Err(LayoutError::NoTracks);
    }
    if let Some(group) = sizes.iter().position(|size| *size == 0) {
        return Err(LayoutError::EmptyGroup { group });
    }
    let count: usize = sizes.iter().sum();
    if count > MAX_TRACKS {
        return Err(LayoutError::TooManyTracks { count });
    }
    Ok(())
}

/// Plans the disc for `groups` of tracks, each group played without gaps.
pub fn plan_layout(groups: &[Vec<PlannedTrack>]) -> Result<DiscLayout, LayoutError> {
    let sizes: Vec<usize> = groups.iter().map(Vec::len).collect();
    check_group_sizes(&sizes)?;
    let count: usize = sizes.iter().sum();

    // (start frame in the file, pregap sectors, isrc) for every track, in order.
    let mut starts = Vec::with_capacity(count);
    let mut position = 0u64;
    for group in groups {
        position += GROUP_GAP_FRAMES;
        for (index, track) in group.iter().enumerate() {
            let pregap = if index == 0 {
                RED_BOOK_PREGAP_SECTORS
            } else {
                0
            };
            starts.push((position, pregap, track.isrc.clone()));
            position += track.frames;
        }
    }
    let total_sectors = position.div_ceil(FRAMES_PER_SECTOR);
    let total_sectors = u32::try_from(total_sectors).map_err(|_| LayoutError::TooLong {
        sectors: total_sectors,
    })?;

    // Where index 1 of each track goes, and where its pregap (if any) begins.
    let placed: Vec<(u32, u32)> = starts
        .iter()
        .map(|(frame, pregap, _)| (nearest_sector(*frame), *pregap))
        .collect();

    let mut tracks = Vec::with_capacity(count);
    for (index, (_, pregap_sectors, isrc)) in starts.into_iter().enumerate() {
        let start_sector = placed[index].0;
        let end = placed
            .get(index + 1)
            .map_or(total_sectors, |(next_start, next_pregap)| {
                next_start - next_pregap
            });
        let number = (index + 1) as u8;
        let length_sectors = end - start_sector;
        if length_sectors < MIN_TRACK_SECTORS {
            return Err(LayoutError::TrackTooShort {
                track: number,
                sectors: length_sectors,
            });
        }
        tracks.push(TrackLayout {
            number,
            start_sector,
            pregap_sectors,
            length_sectors,
            isrc,
        });
    }

    Ok(DiscLayout {
        tracks,
        total_sectors,
    })
}

/// The sector boundary nearest `frame`, halves rounding up.
fn nearest_sector(frame: u64) -> u32 {
    ((frame + FRAMES_PER_SECTOR / 2) / FRAMES_PER_SECTOR) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = CD_SAMPLE_RATE as u64;

    fn track(frames: u64) -> PlannedTrack {
        PlannedTrack { frames, isrc: None }
    }

    /// File frame where each track's audio really starts, following the module's rules.
    fn true_starts(groups: &[Vec<PlannedTrack>]) -> Vec<u64> {
        let mut position = 0;
        let mut starts = Vec::new();
        for group in groups {
            position += GROUP_GAP_FRAMES;
            for track in group {
                starts.push(position);
                position += track.frames;
            }
        }
        starts
    }

    fn assert_consistent(groups: &[Vec<PlannedTrack>], layout: &DiscLayout) {
        let audio: u64 = groups.iter().flatten().map(|t| t.frames).sum();
        let used = audio + GROUP_GAP_FRAMES * groups.len() as u64;
        assert_eq!(
            layout.total_sectors as u64,
            used.div_ceil(FRAMES_PER_SECTOR)
        );
        assert!(layout.total_frames() - used < FRAMES_PER_SECTOR);

        for (track, truth) in layout.tracks.iter().zip(true_starts(groups)) {
            let placed = u64::from(track.start_sector) * FRAMES_PER_SECTOR;
            assert!(
                placed.abs_diff(truth) <= FRAMES_PER_SECTOR / 2,
                "track {} placed at {placed}, audio at {truth}",
                track.number
            );
        }

        // Tracks and their pregaps tile the file with no holes or overlaps.
        let mut cursor = 0;
        for track in &layout.tracks {
            assert_eq!(track.start_sector - track.pregap_sectors, cursor);
            cursor = track.start_sector + track.length_sectors;
        }
        assert_eq!(cursor, layout.total_sectors);
    }

    #[test]
    fn track_one_starts_after_a_two_second_pregap() {
        let groups = vec![vec![track(60 * SECOND)]];
        let layout = plan_layout(&groups).unwrap();
        let first = &layout.tracks[0];
        assert_eq!(first.number, 1);
        assert_eq!(first.pregap_sectors, 150);
        assert_eq!(first.start_sector, 150);
        assert_eq!(first.length_sectors, 60 * 75);
        assert_eq!(layout.total_sectors, 150 + 60 * 75);
        assert_consistent(&groups, &layout);
    }

    #[test]
    fn tracks_inside_a_group_get_no_pregap_and_land_near_their_boundary() {
        // Lengths that are deliberately not whole sectors.
        let groups = vec![vec![
            track(200 * SECOND + 1),
            track(180 * SECOND + 293),
            track(240 * SECOND + 295),
            track(5 * SECOND + 587),
        ]];
        let layout = plan_layout(&groups).unwrap();
        assert_eq!(
            layout
                .tracks
                .iter()
                .map(|t| t.pregap_sectors)
                .collect::<Vec<_>>(),
            vec![150, 0, 0, 0]
        );
        assert_consistent(&groups, &layout);
    }

    #[test]
    fn later_groups_get_a_two_second_pregap() {
        let groups = vec![
            vec![track(100 * SECOND + 17), track(90 * SECOND + 400)],
            vec![track(120 * SECOND + 3)],
            vec![track(30 * SECOND + 300), track(45 * SECOND)],
        ];
        let layout = plan_layout(&groups).unwrap();
        assert_eq!(
            layout
                .tracks
                .iter()
                .map(|t| t.pregap_sectors)
                .collect::<Vec<_>>(),
            vec![150, 0, 150, 150, 0]
        );
        assert_consistent(&groups, &layout);
    }

    #[test]
    fn only_the_end_of_the_disc_is_padded() {
        let groups = vec![vec![track(10 * SECOND + 1)], vec![track(10 * SECOND + 1)]];
        let layout = plan_layout(&groups).unwrap();
        // Audio and gaps use 2 * (88_200 + 441_001) frames; one sector rounds up the end.
        let used = 2 * (GROUP_GAP_FRAMES + 10 * SECOND + 1);
        assert_eq!(layout.total_frames(), used.div_ceil(588) * 588);
        assert_consistent(&groups, &layout);
    }

    #[test]
    fn half_a_sector_rounds_to_the_later_boundary() {
        assert_eq!(nearest_sector(293), 0);
        assert_eq!(nearest_sector(294), 1);
        assert_eq!(nearest_sector(588), 1);
        assert_eq!(nearest_sector(881), 1);
        assert_eq!(nearest_sector(882), 2);
    }

    #[test]
    fn carries_isrcs_through() {
        let groups = vec![vec![
            PlannedTrack {
                frames: 10 * SECOND,
                isrc: Some("USRC17607839".into()),
            },
            track(10 * SECOND),
        ]];
        let layout = plan_layout(&groups).unwrap();
        assert_eq!(layout.tracks[0].isrc.as_deref(), Some("USRC17607839"));
        assert_eq!(layout.tracks[1].isrc, None);
    }

    #[test]
    fn rejects_what_a_cd_cannot_hold() {
        assert_eq!(plan_layout(&[]), Err(LayoutError::NoTracks));
        assert_eq!(
            plan_layout(&[vec![track(10 * SECOND)], vec![]]),
            Err(LayoutError::EmptyGroup { group: 1 })
        );
        let many = vec![(0..100).map(|_| track(10 * SECOND)).collect()];
        assert_eq!(
            plan_layout(&many),
            Err(LayoutError::TooManyTracks { count: 100 })
        );
        assert_eq!(
            plan_layout(&[vec![
                track(10 * SECOND),
                track(3 * SECOND),
                track(10 * SECOND)
            ]]),
            Err(LayoutError::TrackTooShort {
                track: 2,
                sectors: 225
            })
        );
    }
}
