//! The nodes of the playback page. Nothing here talks to Winc or the database.

use crate::language::Language;
use goal_core::review::{Kind, Place, Proof, Review, Step};
use goal_core::store::{Event, Feedback, Goal, Status};
use serde_json::{Value, json};

/// Events shown in the timeline, newest last.
const MAX_EVENTS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// What the user has to judge, checks without a proven pass, and what changed since the last
    /// review.
    Quick,
    #[default]
    Full,
}

pub struct View<'a> {
    pub goal: Option<&'a Goal>,
    pub review: Option<&'a Review>,
    pub events: &'a [Event],
    pub requests: &'a [Feedback],
    pub mode: Mode,
    /// Position in [`visible`], or `None` before the playback starts.
    pub at: Option<usize>,
    /// Whether the lines of the current step are gone from the file.
    pub lost: bool,
    pub language: Language,
}

/// Indexes of the steps that `mode` plays.
pub fn visible(review: &Review, mode: Mode) -> Vec<usize> {
    let unproven = |step: &Step| step.proof.is_some_and(|proof| proof != Proof::Passed);
    let shown =
        |step: &Step| mode == Mode::Full || step.kind == Kind::Ask || step.fresh || unproven(step);
    (0..review.steps.len())
        .filter(|&at| shown(&review.steps[at]))
        .collect()
}

/// Name and tone of a kind of step.
pub fn label(kind: Kind, language: Language) -> (&'static str, &'static str) {
    let (english, korean, tone) = match kind {
        Kind::Problem => ("Problem", "문제", "error"),
        Kind::Decision => ("Decision", "설계", "info"),
        Kind::Change => ("Change", "변경", "info"),
        Kind::Test => ("Check", "검증", "success"),
        Kind::Ask => ("Your call", "판단 필요", "warning"),
    };
    (language.pick(english, korean), tone)
}

pub fn position(place: &Place) -> String {
    if place.start == place.end {
        format!("{}:{}", place.file, place.start)
    } else {
        format!("{}:{}-{}", place.file, place.start, place.end)
    }
}

fn muted(text: impl Into<String>) -> Value {
    json!({"type": "text", "muted": true, "text": text.into()})
}

fn toned(text: impl Into<String>, tone: &str) -> Value {
    json!({"type": "text", "tone": tone, "text": text.into()})
}

/// A few colored words inside a line. `tone` colors whole paragraphs, so this maps it to the
/// terminal color of the theme.
fn tag(text: impl Into<String>, tone: &str) -> Value {
    let color = match tone {
        "error" => "ansi:red",
        "warning" => "ansi:yellow",
        "success" => "ansi:green",
        _ => "ansi:blue",
    };
    json!({"text": text.into(), "fg": color, "bold": true})
}

fn row(children: Vec<Value>) -> Value {
    json!({"type": "box", "direction": "row", "gap": 8, "children": children})
}

pub fn nodes(view: &View) -> Vec<Value> {
    let language = view.language;
    let Some(goal) = view.goal else {
        return vec![
            json!({"type": "heading", "text": language.pick("No goal yet", "아직 Goal이 없습니다")}),
            muted(language.pick(
                "Run Claude Code in a terminal and ask it for something. Your first request becomes the goal.",
                "터미널에서 Claude Code를 실행하고 작업을 요청하면 첫 요청이 Goal이 됩니다.",
            )),
        ];
    };
    let mut nodes = vec![json!({"type": "heading", "text": goal.title})];
    nodes.push(status(goal, view.review, language));
    match view.review {
        Some(review) => playback(&mut nodes, view, goal, review),
        None => nodes.push(muted(language.pick(
            "When the work is done, run /neati:playback in Claude Code. The review appears here.",
            "작업이 끝나면 Claude Code에서 /neati:playback 을 실행하세요. 리뷰가 여기에 나타납니다.",
        ))),
    }
    requests(&mut nodes, view.requests, language);
    nodes.push(timeline(view.events, language));
    nodes
}

fn status(goal: &Goal, review: Option<&Review>, language: Language) -> Value {
    let (english, korean, tone) = match goal.status {
        Status::Working => ("Working", "작업 중", "info"),
        Status::Waiting => ("Ready for review", "검토 대기", "warning"),
        Status::Approved => ("Approved", "승인됨", "success"),
    };
    let mut spans = vec![tag(language.pick(english, korean), tone)];
    if let Some(review) = review {
        let (files, added, removed) = (review.files, review.added, review.removed);
        let files = match language {
            Language::English if files == 1 => "1 file".to_owned(),
            Language::English => format!("{files} files"),
            Language::Korean => format!("파일 {files}개"),
        };
        spans.push(json!({"text": format!("  ·  {files}  +{added} −{removed}"), "dim": true}));
    }
    json!({"type": "text", "spans": spans})
}

fn playback(nodes: &mut Vec<Value>, view: &View, goal: &Goal, review: &Review) {
    let language = view.language;
    let steps = visible(review, view.mode);
    let quick = visible(review, Mode::Quick).len();
    let mode = |id: &str, text: String, mode: Mode| {
        json!({"type": "box", "id": id, "click": true, "selected": view.mode == mode,
               "children": [{"type": "text", "text": text}]})
    };
    nodes.push(row(vec![
        mode(
            "mode:full",
            format!("{} {}", language.pick("All", "전체"), review.steps.len()),
            Mode::Full,
        ),
        mode(
            "mode:quick",
            format!(
                "{} {quick}",
                language.pick("Needs judgement", "판단할 것만")
            ),
            Mode::Quick,
        ),
    ]));
    let current = view
        .at
        .and_then(|at| Some((at, &review.steps[*steps.get(at)?])));
    match current {
        None => {
            nodes.push(
                json!({"type": "box", "style": "surface", "gap": 10, "children": [
                    {"type": "markdown", "source": review.summary},
                ]}),
            );
            if steps.is_empty() {
                nodes.push(muted(language.pick(
                    "Nothing needs your judgement.",
                    "따로 판단할 항목이 없습니다.",
                )));
            } else {
                nodes.push(json!({"type": "button", "id": "next", "primary": true,
                                  "icon": "winc:run", "text": language.pick("Play review", "리뷰 재생")}));
            }
        }
        Some((at, step)) => {
            let done = (at + 1) as f64 / steps.len() as f64;
            nodes.push(json!({"type": "progress", "value": done,
                              "text": format!("{} / {}", at + 1, steps.len())}));
            nodes.push(card(step, view.lost, language));
            let forward = if at + 1 < steps.len() {
                json!({"type": "button", "id": "next", "primary": true, "text": language.pick("Next", "다음")})
            } else if goal.status == Status::Waiting {
                approve(true, language)
            } else {
                json!({"type": "button", "id": "next", "text": language.pick("Next", "다음"), "disabled": true})
            };
            nodes.push(row(vec![
                json!({"type": "button", "id": "previous", "text": language.pick("Back", "이전"), "disabled": at == 0}),
                forward,
            ]));
            if goal.status != Status::Approved {
                nodes.push(
                    json!({"type": "input", "id": "request", "multiline": true, "minLines": 2,
                                  "submit": "enter", "value": "",
                                  "placeholder": language.pick("Request a change here… (Enter sends it to Claude)", "이 부분에 수정 요청… (Enter로 Claude에 전달)")}),
                );
            }
        }
    }
    nodes.push(json!({"type": "separator"}));
    let list = steps.iter().enumerate().map(|(at, &index)| {
        let step = &review.steps[index];
        let (name, tone) = label(step.kind, language);
        let mut spans = vec![
            tag(format!("{name}  "), tone),
            json!({"text": step.title}),
        ];
        if step.fresh {
            spans.push(tag(language.pick("  Changed", "  새로 바뀜"), "warning"));
        }
        json!({"type": "box", "id": format!("step:{at}"), "click": true, "selected": view.at == Some(at),
               "children": [{"type": "text", "spans": spans}]})
    });
    nodes.push(json!({"type": "box", "gap": 2, "children": list.collect::<Vec<_>>()}));
    if !review.uncovered.is_empty() {
        let count = review.uncovered.len();
        nodes.push(toned(
            match language {
                Language::English => format!("Changed files the review does not explain: {count}"),
                Language::Korean => format!("리뷰에서 설명하지 않은 파일 {count}개"),
            },
            "warning",
        ));
        let files = (review.uncovered.iter().enumerate())
            .map(|(at, file)| json!({"type": "link", "id": format!("file:{at}"), "text": file}));
        nodes.push(json!({"type": "box", "gap": 2, "children": files.collect::<Vec<_>>()}));
    }
    let at_end = view.at.is_some_and(|at| at + 1 == steps.len());
    if goal.status == Status::Waiting && !at_end {
        nodes.push(approve(false, language));
    }
}

fn approve(primary: bool, language: Language) -> Value {
    json!({"type": "button", "id": "approve", "icon": "winc:check", "primary": primary, "text": language.pick("Approve goal", "Goal 승인")})
}

fn card(step: &Step, lost: bool, language: Language) -> Value {
    let (name, tone) = label(step.kind, language);
    let mut children = vec![
        json!({"type": "text", "spans": [tag(name, tone)]}),
        json!({"type": "heading", "text": step.title}),
        json!({"type": "markdown", "source": step.why}),
    ];
    if let Some(command) = &step.command {
        children.push(json!({"type": "code", "language": "shellscript", "text": command}));
    }
    if let Some(proof) = step.proof {
        let (english, korean, tone) = match proof {
            Proof::Passed => ("Recorded run: passed", "실행 기록 확인: 성공", "success"),
            Proof::Outdated => (
                "Passed, but the code changed afterwards",
                "성공했지만 그 뒤에 코드가 수정됨",
                "warning",
            ),
            Proof::Failed => ("Recorded run: failed", "실행 기록 확인: 실패", "error"),
            Proof::Unclear => (
                "It ran, but whether it passed is unknown (pipe, background, …)",
                "실행했지만 성공 여부를 확인할 수 없음 (파이프, 백그라운드 등)",
                "warning",
            ),
            Proof::Missing => (
                "No recorded run of this command",
                "이 명령을 실행한 기록이 없음",
                "error",
            ),
        };
        children.push(toned(language.pick(english, korean), tone));
    }
    if let Some(place) = &step.place {
        children.push(row(vec![
            json!({"type": "link", "id": "open", "text": position(place)}),
            json!({"type": "button", "id": "diff", "subtle": true, "text": language.pick("View diff", "Diff 보기")}),
        ]));
        if lost {
            children.push(toned(
                language.pick(
                    "This code changed after the review, so the position may be off",
                    "리뷰 이후 이 코드가 바뀌어 위치가 정확하지 않을 수 있음",
                ),
                "warning",
            ));
        }
    }
    json!({"type": "box", "id": "card", "style": "card", "gap": 10, "children": children})
}

fn requests(nodes: &mut Vec<Value>, requests: &[Feedback], language: Language) {
    if requests.is_empty() {
        return;
    }
    nodes.push(toned(
        match language {
            Language::English => format!("Open change requests: {}", requests.len()),
            Language::Korean => format!("처리 대기 중인 수정 요청 {}개", requests.len()),
        },
        "info",
    ));
    for request in requests {
        nodes.push(muted(format!("{} — {}", request.step, request.text)));
    }
}

fn timeline(events: &[Event], language: Language) -> Value {
    let from = events.len().saturating_sub(MAX_EVENTS);
    let start = events.first().map_or(0, |event| event.at);
    let rows = events[from..].iter().map(|event| {
        let (english, korean) = match event.kind.as_str() {
            "prompt" => ("Request", "요청"),
            "reply" => ("Reply", "응답"),
            "command" => ("Run", "실행"),
            "background" => ("Background", "백그라운드"),
            "edit" => ("Edit", "수정"),
            "subagent" => ("Subagent", "서브에이전트"),
            _ => ("Tool", "도구"),
        };
        let name = language.pick(english, korean);
        let failed = language.pick(" failed", " 실패");
        let minutes = (event.at - start) / 60;
        let line = event.text.lines().next().unwrap_or_default();
        let tone = if event.ok { "info" } else { "error" };
        json!({"type": "text", "spans": [
            {"text": format!("+{minutes}{}  ", language.pick("m", "분")), "dim": true},
            tag(format!("{name}{}  ", if event.ok { "" } else { failed }), tone),
            {"text": goal_core::clip(line, 90)},
        ]})
    });
    json!({"type": "tabs", "id": "timeline", "kind": "disclosure",
           "titles": [format!("{} {}", language.pick("Timeline", "작업 타임라인"), events.len())],
           "children": [{"type": "box", "style": "rail", "gap": 4, "children": rows.collect::<Vec<_>>()}]})
}
