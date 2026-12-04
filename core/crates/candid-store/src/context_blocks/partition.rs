use super::*;

const IDLE_MS: i64 = 5 * 60_000;
const MAX_BLOCK_MS: i64 = 60 * 60_000;
const RETURN_MS: i64 = 90_000;
const NEW_GOAL_MS: i64 = 2 * 60_000;
/// Without a known topic a block is a slice of continuous work, cut at a window change near this length rather
/// than at every window change (which produced one block per window switch, a median of about a minute).
const UNKNOWN_BLOCK_MS: i64 = 30 * 60_000;
/// A different concrete object (document, conversation) holding attention this long starts its own block.
const NEW_ANCHOR_MS: i64 = 5 * 60_000;
const POINT_WEIGHT_MS: i64 = 30_000;

#[derive(Clone, Copy)]
struct Piece<'a> {
    evidence: &'a Evidence,
    time: TimeRange,
}

impl Piece<'_> {
    fn has_outcome(self) -> bool {
        self.evidence.outcome_at(self.time.start_ms).is_some()
    }
}

pub(super) struct Island<'a> {
    pub(super) time: TimeRange,
    pieces: Vec<Piece<'a>>,
    natural_starts: Vec<i64>,
}

pub struct BlockTimeline<'a> {
    pub(super) islands: Vec<Island<'a>>,
    passive: Vec<Piece<'a>>,
    natural_boundaries: Vec<i64>,
    gaps: Vec<TimeRange>,
}

/// The caller supplies the current admitted evidence, observed interruptions, and timestamps of
/// natural transitions (for example, a confirmed segment boundary).
impl<'a> BlockTimeline<'a> {
    pub fn new(
        evidence: &'a [Evidence],
        interruptions: &[Interruption],
        natural_boundaries: &[i64],
    ) -> Result<Self> {
        Self::in_window(evidence, interruptions, natural_boundaries, None)
    }

    pub(super) fn in_window(
        evidence: &'a [Evidence],
        interruptions: &[Interruption],
        natural_boundaries: &[i64],
        window: Option<TimeRange>,
    ) -> Result<Self> {
        let (edges, gaps) = observed_edges(interruptions)?;
        let mut active = Vec::new();
        let mut passive = Vec::new();
        let mut refs = BTreeMap::new();
        let mut revisions = BTreeMap::new();
        let mut audio = BTreeMap::<_, Vec<_>>::new();
        for entry in evidence {
            let time = entry.checked_time()?;
            if let Some(first) = refs.insert(&entry.reference, entry) {
                if first != entry {
                    return Err(invalid("conflicting evidence copies"));
                }
                continue;
            }
            let object = (&entry.reference.kind, &entry.reference.id);
            let rev = &entry.reference.revision;
            if revisions.insert(object, rev).is_some_and(|old| old != rev) {
                return Err(invalid("multiple current evidence revisions"));
            }
            if let Some(EvidenceSpan::AudioMs { start, end }) = entry.reference.span {
                audio.entry(object).or_default().push((start, end));
            }
            let Some(time) = time else { continue };
            if entry.activity == Activity::Passive
                && window.is_some_and(|w| time.start_ms < w.start_ms || time.start_ms >= w.end_ms)
            {
                continue;
            }
            let Some(time) = window.map_or(Some(time), |w| w.intersection(time)) else {
                continue;
            };
            if entry.activity == Activity::Passive {
                passive.push(Piece {
                    evidence: entry,
                    time,
                });
                continue;
            }
            collect_active(entry, time, &edges, &mut active);
        }
        for spans in audio.values_mut() {
            spans.sort_unstable();
            if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
                return Err(invalid("overlapping selectors for the same audio evidence"));
            }
        }
        let piece_key = |piece: Piece<'a>| (piece.time.start_ms, &piece.evidence.reference);
        passive.sort_unstable_by_key(|piece| piece_key(*piece));
        active.sort_unstable_by_key(|(band, piece)| (*band, piece_key(*piece)));
        let mut natural_boundaries = natural_boundaries.to_vec();
        natural_boundaries.sort_unstable();
        natural_boundaries.dedup();
        Ok(Self {
            islands: active_islands(active),
            passive,
            natural_boundaries,
            gaps,
        })
    }

    /// Half-open observed coverage gaps in the supplied snapshot, including gaps spanned by audio.
    pub fn coverage_gaps(&self) -> &[TimeRange] {
        &self.gaps
    }

    pub fn partition(&self) -> Vec<BlockDraft> {
        self.islands
            .iter()
            .flat_map(|island| self.cut_island(island))
            .collect()
    }

    pub(super) fn cut_island(&self, island: &Island<'a>) -> Vec<BlockDraft> {
        let mut natural = island.natural_starts.clone();
        let first = self
            .natural_boundaries
            .partition_point(|&at| at <= island.time.start_ms);
        let last = self
            .natural_boundaries
            .partition_point(|&at| at < island.time.end_ms);
        let transitions = &self.natural_boundaries[first..last];
        natural.extend_from_slice(transitions);
        natural.sort_unstable();
        natural.dedup();

        let runs = topic_runs(&island.pieces);
        let themes = theme_windows(island.time, &runs);
        let windows = cap_windows(&themes, &natural);
        self.assign(island, &windows)
    }

    fn assign(&self, island: &Island<'a>, windows: &[ThemeWindow<'a>]) -> Vec<BlockDraft> {
        let mut active = vec![Vec::new(); windows.len()];
        for piece in &island.pieces {
            let first = windows.partition_point(|window| window.time.end_ms <= piece.time.start_ms);
            for (window, members) in windows[first..].iter().zip(&mut active[first..]) {
                if window.time.start_ms >= piece.time.end_ms {
                    break;
                }
                if let Some(time) = window.time.intersection(piece.time) {
                    members.push(Piece { time, ..*piece });
                }
            }
        }

        windows
            .iter()
            .zip(active)
            .filter_map(|(window, pieces)| {
                let first = pieces.first()?;
                let time = TimeRange {
                    start_ms: first.time.start_ms,
                    end_ms: pieces.iter().map(|piece| piece.time.end_ms).max()?,
                };
                // The main line is the concrete object the block spends the most time on (a point record counts
                // as half a minute); the topic that opened the window is often a brief first visit (a page opened
                // once) that would push the rest aside. On a tie the opening topic stays, then the earliest.
                let mut weight = BTreeMap::<&StrongAnchor, AnchorWeight>::new();
                for piece in &pieces {
                    let start = piece.time.start_ms;
                    let end = piece.time.end_ms.max(start.saturating_add(POINT_WEIGHT_MS));
                    for anchor in &piece.evidence.topic.strong {
                        let entry = weight.entry(anchor).or_insert(AnchorWeight {
                            ms: 0,
                            through: start,
                            opening: window.primary.strong.contains(anchor),
                            first: start,
                        });
                        // Corroborating records keep their citations. Their overlapping time counts once.
                        entry.ms += end.saturating_sub(start.max(entry.through)).max(0);
                        entry.through = entry.through.max(end);
                    }
                }
                let dominant = weight
                    .iter()
                    .max_by_key(|(anchor, weight)| (weight.ms, weight.opening, std::cmp::Reverse(weight.first), std::cmp::Reverse(**anchor)))
                    .and_then(|(anchor, _)| {
                        pieces
                            .iter()
                            .map(|piece| &piece.evidence.topic)
                            .find(|topic| topic.strong.contains(*anchor))
                    });
                let primary = dominant
                    .or_else(|| {
                        pieces
                            .iter()
                            .find(|piece| same_topic(window.primary, &piece.evidence.topic))
                            .map(|_| window.primary)
                    })
                    .or_else(|| {
                        pieces
                            .iter()
                            .map(|piece| &piece.evidence.topic)
                            .find(|topic| topic.known())
                    })
                    .unwrap_or(window.primary);
                let mut members: Vec<_> = pieces
                    .iter()
                    .map(|piece| {
                        let role = if !primary.known() || same_topic(primary, &piece.evidence.topic)
                        {
                            Role::Main
                        } else {
                            Role::Side
                        };
                        piece.evidence.member(piece.time, role)
                    })
                    .collect();

                // A passive record belongs to the block containing its occurrence start. A planned
                // duration is retained as metadata and does not assert actual activity across blocks.
                let first_passive = self
                    .passive
                    .partition_point(|piece| piece.time.start_ms < time.start_ms);
                for piece in &self.passive[first_passive..] {
                    if piece.time.start_ms >= time.end_ms {
                        break;
                    }
                    let clipped = TimeRange {
                        start_ms: piece.time.start_ms,
                        end_ms: piece.time.end_ms.min(time.end_ms),
                    };
                    let role = if primary.known() && same_topic(primary, &piece.evidence.topic) {
                        Role::Main
                    } else {
                        Role::Side
                    };
                    members.push(piece.evidence.member(clipped, role));
                }
                members.sort_unstable_by(|a, b| {
                    a.time
                        .start_ms
                        .cmp(&b.time.start_ms)
                        .then_with(|| a.reference.cmp(&b.reference))
                });
                let sources = members.iter().map(|member| member.source.clone()).collect();
                let reference = &first.evidence.reference;
                let id_seed = serde_json::to_vec(&(time.start_ms, &reference.kind, &reference.id))
                    .expect("primitive block identity");
                Some(BlockDraft {
                    id: format!("block:{}", crate::sha256_hex(id_seed)),
                    time,
                    sources,
                    primary: primary.clone(),
                    members,
                    layout_event_ids: BTreeSet::new(),
                })
            })
            .collect()
    }
}

struct AnchorWeight {
    ms: i64,
    through: i64,
    opening: bool,
    first: i64,
}

struct Edge {
    at: i64,
    blocks_desktop: bool,
}

fn observed_edges(interruptions: &[Interruption]) -> Result<(Vec<Edge>, Vec<TimeRange>)> {
    let mut changes = BTreeMap::<_, i64>::new();
    let mut gaps = Vec::new();
    for interruption in interruptions {
        interruption
            .time
            .duration()
            .ok_or_else(|| invalid("interruption range"))?;
        *changes.entry(interruption.time.start_ms).or_default() += 1;
        *changes.entry(interruption.time.end_ms).or_default() -= 1;
        if interruption.kind == InterruptionKind::MissingHeartbeat {
            gaps.push(interruption.time);
        }
    }
    let mut count = 0;
    let edges = changes
        .into_iter()
        .map(|(at, delta)| {
            count += delta;
            Edge {
                at,
                blocks_desktop: count > 0,
            }
        })
        .collect();
    gaps.sort_unstable();
    let mut merged: Vec<TimeRange> = Vec::new();
    for gap in gaps {
        if let Some(last) = merged.last_mut().filter(|last| last.end_ms >= gap.start_ms) {
            last.end_ms = last.end_ms.max(gap.end_ms);
        } else {
            merged.push(gap);
        }
    }
    Ok((edges, merged))
}

fn collect_active<'a>(
    evidence: &'a Evidence,
    mut time: TimeRange,
    edges: &[Edge],
    active: &mut Vec<(usize, Piece<'a>)>,
) {
    let first = edges.partition_point(|edge| edge.at <= time.start_ms);
    let last = edges.partition_point(|edge| edge.at < time.end_ms);
    let mut band = first;
    let end_ms = time.end_ms;
    loop {
        time.end_ms = edges.get(band).map_or(end_ms, |edge| edge.at.min(end_ms));
        let desktop_blocked = band > 0 && edges[band - 1].blocks_desktop;
        if evidence.activity != Activity::Desktop || !desktop_blocked {
            active.push((band, Piece { evidence, time }));
        }
        if band == last {
            break;
        }
        band += 1;
        time.start_ms = time.end_ms;
    }
}

fn active_islands(active: Vec<(usize, Piece<'_>)>) -> Vec<Island<'_>> {
    let mut islands: Vec<Island<'_>> = Vec::new();
    let mut previous_band = None;
    let mut confirmed_through: i64 = 0;
    for (band, piece) in active {
        let from = piece.time.start_ms;
        let through = piece.evidence.occurrence.confirmed_through(piece.time);
        if previous_band != Some(band) || from.saturating_sub(confirmed_through) >= IDLE_MS {
            islands.push(Island {
                time: piece.time,
                pieces: vec![piece],
                natural_starts: Vec::new(),
            });
            confirmed_through = through;
        } else if let Some(island) = islands.last_mut() {
            if from > island.time.end_ms {
                island.natural_starts.push(from);
            }
            island.time.end_ms = island.time.end_ms.max(piece.time.end_ms);
            island.pieces.push(piece);
            confirmed_through = confirmed_through.max(through);
        }
        previous_band = Some(band);
    }
    islands
}

struct Run<'a> {
    topic: &'a Topic,
    start_ms: i64,
    confirmed_through: i64,
    outcome: bool,
}

struct ThemeWindow<'a> {
    time: TimeRange,
    primary: &'a Topic,
}

fn same_topic(a: &Topic, b: &Topic) -> bool {
    // A representative supports its own candidate even when it has only one weak signal.
    a.matches(b) || std::ptr::eq(a, b)
}

fn topic_runs<'a>(pieces: &[Piece<'a>]) -> Vec<Run<'a>> {
    let mut runs: Vec<Run<'a>> = Vec::new();
    for contemporaries in pieces.chunk_by(|a, b| a.time.start_ms == b.time.start_ms) {
        let latest = runs.last().map(|run| run.topic);
        let representative = contemporaries
            .iter()
            .max_by_key(|piece| {
                let entry = piece.evidence;
                (
                    entry.topic.known() && piece.has_outcome(),
                    latest.is_some_and(|topic| same_topic(topic, &entry.topic)),
                    !entry.topic.strong.is_empty(),
                    entry.topic.goal.is_some(),
                    entry.topic.weak.len(),
                    std::cmp::Reverse(&entry.reference),
                )
            })
            .expect("nonempty run start");
        let topic = &representative.evidence.topic;
        let mut confirmed_through = representative
            .evidence
            .occurrence
            .confirmed_through(representative.time);
        let mut outcome = representative.has_outcome();
        for piece in contemporaries
            .iter()
            .filter(|piece| same_topic(topic, &piece.evidence.topic))
        {
            confirmed_through =
                confirmed_through.max(piece.evidence.occurrence.confirmed_through(piece.time));
            outcome |= piece.has_outcome();
        }
        if let Some(run) = runs.last_mut().filter(|run| same_topic(run.topic, topic)) {
            run.confirmed_through = run.confirmed_through.max(confirmed_through);
            run.outcome |= outcome;
        } else {
            runs.push(Run {
                topic,
                start_ms: representative.time.start_ms,
                confirmed_through,
                outcome,
            });
        }
    }
    runs
}

fn theme_windows<'a>(time: TimeRange, runs: &[Run<'a>]) -> Vec<ThemeWindow<'a>> {
    let mut primary = runs[0].topic;
    let mut start_ms = time.start_ms;
    let mut windows = Vec::new();
    for (i, run) in runs.iter().enumerate().skip(1) {
        if !primary.known() {
            primary = run.topic;
            continue;
        }
        if same_topic(primary, run.topic) {
            continue;
        }
        let next = runs.get(i + 1);
        let conflicts = primary.conflicts(run.topic);
        if !conflicts
            && next.is_some_and(|next| {
                primary.shares_anchor(next.topic)
                    && !primary.conflicts(next.topic)
                    && next.start_ms.saturating_sub(run.start_ms) <= RETURN_MS
            })
        {
            continue;
        }
        let verified_output =
            run.outcome && (conflicts || primary.has_distinct_output_target(run.topic));
        let held = run.confirmed_through.saturating_sub(run.start_ms);
        let sustained_goal = conflicts && held > NEW_GOAL_MS;
        let distinct_anchor = !primary.strong.is_empty()
            && !run.topic.strong.is_empty()
            && !primary.shares_anchor(run.topic);
        let sustained_anchor = distinct_anchor && held > NEW_ANCHOR_MS;
        if verified_output || sustained_goal || sustained_anchor {
            windows.push(ThemeWindow {
                time: TimeRange {
                    start_ms,
                    end_ms: run.start_ms,
                },
                primary,
            });
            primary = run.topic;
            start_ms = run.start_ms;
        }
    }
    windows.push(ThemeWindow {
        time: TimeRange {
            start_ms,
            end_ms: time.end_ms,
        },
        primary,
    });
    windows
}

fn cap_windows<'a>(themes: &[ThemeWindow<'a>], natural: &[i64]) -> Vec<ThemeWindow<'a>> {
    let mut windows = Vec::new();
    for theme in themes {
        let limit = if theme.primary.known() { MAX_BLOCK_MS } else { UNKNOWN_BLOCK_MS };
        let mut start_ms = theme.time.start_ms;
        while start_ms < theme.time.end_ms {
            let cap = start_ms.saturating_add(limit).min(theme.time.end_ms);
            // A transition close to the opening should not produce a tiny leading block just because
            // the overall stretch exceeds the cap.
            let earliest = start_ms.saturating_add(limit / 2);
            let first = natural.partition_point(|&at| at < earliest);
            let end_ms = if cap < theme.time.end_ms {
                let last = natural.partition_point(|&at| at <= cap);
                natural[first..last].last().copied().unwrap_or(cap)
            } else {
                cap
            };
            windows.push(ThemeWindow {
                time: TimeRange { start_ms, end_ms },
                primary: theme.primary,
            });
            start_ms = end_ms;
        }
    }
    windows
}
