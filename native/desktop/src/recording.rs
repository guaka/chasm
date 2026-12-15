use super::*;
use audio::{LiveEvent, RowStamp};
use std::time::Instant;

#[derive(Clone, Copy)]
struct Held {
    track: usize,
    column: usize,
    start: RowStamp,
    released: bool,
}

pub(super) struct Recording {
    step: Option<(Instant, usize, usize)>,
    live: bool,
    held: [Option<Held>; 16],
    group: [Option<u64>; MAX_TRACKS],
    releases: [Option<(u64, u8)>; MAX_TRACKS],
    last: Option<(RowStamp, [u8; MAX_TRACKS])>,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            step: None,
            live: false,
            held: [None; 16],
            group: [None; MAX_TRACKS],
            releases: [None; MAX_TRACKS],
            last: None,
        }
    }
}
fn column(cell: &mut Cell, index: usize) -> &mut Option<u8> {
    if index == 0 {
        &mut cell.note
    } else {
        &mut cell.extra_notes[index - 1]
    }
}
impl Recording {
    fn release(&mut self, song: &mut Song, pad: usize, end: RowStamp) -> bool {
        let Some(h) = self.held[pad] else {
            return false;
        };
        if end.serial <= h.start.serial {
            self.held[pad].as_mut().unwrap().released = true;
            return false;
        }
        self.held[pad] = None;
        if (end.pattern, end.row) == (h.start.pattern, h.start.row) {
            return false;
        }
        let Some(cell) = song
            .patterns
            .get_mut(end.pattern)
            .and_then(|p| p.rows.get_mut(end.row))
            .and_then(|r| r.get_mut(h.track))
        else {
            return false;
        };
        if column(cell, h.column).is_some() || (cell.note == Some(OFF) && !cell.primary_only) {
            return false;
        }
        // A later chord on this row may replace old notes. Preserve releases
        // we just wrote for columns the new chord does not retrigger.
        let mask = self.releases[h.track]
            .filter(|(serial, _)| *serial == end.serial)
            .map_or(0, |(_, mask)| mask);
        self.releases[h.track] = Some((end.serial, mask | (1 << h.column)));
        *column(cell, h.column) = Some(OFF);
        if h.column == 0 {
            cell.primary_only = true
        }
        true
    }
    fn boundary(&mut self, song: &mut Song, stamp: RowStamp, rows: [u8; MAX_TRACKS]) -> bool {
        self.last = Some((stamp, rows));
        let mut changed = false;
        for pad in 0..16 {
            let Some(h) = self.held[pad] else { continue };
            if h.start.serial >= stamp.serial {
                continue;
            }
            let row = rows[h.track] as usize;
            if h.released {
                changed |= self.release(song, pad, RowStamp { row, ..stamp });
                continue;
            }
            if let Some(cell) = song
                .patterns
                .get_mut(stamp.pattern)
                .and_then(|p| p.rows.get_mut(row))
                .and_then(|r| r.get_mut(h.track))
                && (column(cell, h.column).is_some()
                    || (cell.note == Some(OFF) && !cell.primary_only))
            {
                self.held[pad] = None;
            }
        }
        changed
    }
    fn hit(
        &mut self,
        app: &mut App,
        pad: usize,
        route: PadRoute,
        velocity: u8,
        time: Instant,
        position: Option<RowStamp>,
    ) -> bool {
        let track = route.track;
        if track >= app.song.tracks.len() || route.instrument >= app.song.instruments.len() {
            return false;
        }
        if velocity == 0 {
            return position.is_some_and(|s| self.release(&mut app.song, pad, s));
        }
        let stamp = if let Some(s) = position {
            if !self.live {
                app.remember();
                self.live = true
            }
            s
        } else {
            let p = app.pattern;
            let pattern = &app.song.patterns[p];
            let row = if let Some((t, pattern_id, row)) = self.step
                && pattern_id == p
                && time.saturating_duration_since(t) < Duration::from_millis(50)
            {
                row
            } else {
                let row = app.cursor.row;
                self.step = Some((time, p, row));
                self.group.fill(None);
                app.cursor.row = (row + app.step) % pattern.track_length(app.cursor.ch);
                app.cursor.field = 0;
                app.cursor.select(false);
                app.remember();
                row
            };
            RowStamp {
                pattern: p,
                row: row % app.song.patterns[p].track_length(track),
                serial: 0,
            }
        };
        let Some(pattern) = app.song.patterns.get_mut(stamp.pattern) else {
            return false;
        };
        let Some(cell) = pattern
            .rows
            .get_mut(stamp.row)
            .and_then(|r| r.get_mut(track))
        else {
            return false;
        };
        let first = self.group[track] != Some(stamp.serial);
        self.held[pad] = None;
        let free = |i: usize| {
            !self
                .held
                .iter()
                .flatten()
                .any(|h| h.track == track && h.column == i)
        };
        let Some(slot) =
            (0..4).find(|&i| free(i) && (first || matches!(column(cell, i), None | Some(OFF))))
        else {
            return false;
        };
        if first {
            self.group[track] = Some(stamp.serial);
            cell.note = None;
            cell.primary_only = false;
            cell.extra_notes = [None; 3];
            if let Some((serial, mask)) = self.releases[track]
                && serial == stamp.serial
            {
                for i in 0..4 {
                    if mask & (1 << i) != 0 {
                        *column(cell, i) = Some(OFF);
                    }
                }
            }
            cell.volume = 0;
        }
        *column(cell, slot) = Some(route.note);
        cell.primary_only = cell.note == Some(OFF);
        cell.instrument = route.instrument;
        cell.volume = cell.volume.max(velocity);
        pattern.note_columns[track] = pattern.note_columns[track].max(slot as u8 + 1);
        if position.is_some() && route.gated {
            self.held[pad] = Some(Held {
                track,
                column: slot,
                start: stamp,
                released: false,
            });
        }
        true
    }
}
impl App {
    pub(super) fn record_event(&mut self, event: LiveEvent) {
        let mut rec = std::mem::take(&mut self.input.recording);
        let changed = match event {
            LiveEvent::Hit {
                pad,
                route,
                velocity,
                time,
                position,
            } => rec.hit(self, pad, route, velocity, time, position),
            LiveEvent::Boundary(stamp, rows) => rec.boundary(&mut self.song, stamp, rows),
            LiveEvent::Reset => {
                let mut changed = false;
                if let Some((stamp, rows)) = rec.last {
                    for pad in 0..16 {
                        if let Some(h) = rec.held[pad] {
                            let Some(p) = self.song.patterns.get(stamp.pattern) else {
                                continue;
                            };
                            let row = (rows[h.track] as usize + 1) % p.track_length(h.track);
                            changed |= rec.release(
                                &mut self.song,
                                pad,
                                RowStamp {
                                    row,
                                    serial: stamp.serial + 1,
                                    ..stamp
                                },
                            );
                        }
                    }
                }
                rec = Recording::default();
                changed
            }
            LiveEvent::Raw(_) => false,
        };
        self.input.recording = rec;
        if changed {
            self.change();
        }
    }
}
