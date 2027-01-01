//! The nodes of the playback page. Nothing here talks to Winc or the database.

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

pub fn label(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Problem => ("문제", "error"),
        Kind::Decision => ("설계", "info"),
        Kind::Change => ("변경", "info"),
        Kind::Test => ("검증", "success"),
        Kind::Ask => ("판단 필요", "warning"),
    }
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
    let Some(goal) = view.goal else {
        return vec![
            json!({"type": "heading", "text": "아직 Goal이 없습니다"}),
            muted("터미널에서 Claude Code를 실행하고 작업을 요청하면 첫 요청이 Goal이 됩니다."),
        ];
    };
    let mut nodes = vec![json!({"type": "heading", "text": goal.title})];
    nodes.push(status(goal, view.review));
    match view.review {
        Some(review) => playback(&mut nodes, view, goal, review),
        None => nodes.push(muted(
            "작업이 끝나면 Claude Code에서 /neati:playback 을 실행하세요. 리뷰가 여기에 나타납니다.",
        )),
    }
    requests(&mut nodes, view.requests);
    nodes.push(timeline(view.events));
    nodes
}

fn status(goal: &Goal, review: Option<&Review>) -> Value {
    let (text, tone) = match goal.status {
        Status::Working => ("작업 중", "info"),
        Status::Waiting => ("검토 대기", "warning"),
        Status::Approved => ("승인됨", "success"),
    };
    let mut spans = vec![tag(text, tone)];
    if let Some(review) = review {
        let (files, added, removed) = (review.files, review.added, review.removed);
        spans.push(
            json!({"text": format!("  ·  파일 {files}개  +{added} −{removed}"), "dim": true}),
        );
    }
    json!({"type": "text", "spans": spans})
}

fn playback(nodes: &mut Vec<Value>, view: &View, goal: &Goal, review: &Review) {
    let steps = visible(review, view.mode);
    let quick = visible(review, Mode::Quick).len();
    let mode = |id: &str, text: String, mode: Mode| {
        json!({"type": "box", "id": id, "click": true, "selected": view.mode == mode,
               "children": [{"type": "text", "text": text}]})
    };
    nodes.push(row(vec![
        mode(
            "mode:full",
            format!("전체 {}", review.steps.len()),
            Mode::Full,
        ),
        mode("mode:quick", format!("판단할 것만 {quick}"), Mode::Quick),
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
                nodes.push(muted("따로 판단할 항목이 없습니다."));
            } else {
                nodes.push(json!({"type": "button", "id": "next", "primary": true,
                                  "icon": "winc:run", "text": "리뷰 재생"}));
            }
        }
        Some((at, step)) => {
            let done = (at + 1) as f64 / steps.len() as f64;
            nodes.push(json!({"type": "progress", "value": done,
                              "text": format!("{} / {}", at + 1, steps.len())}));
            nodes.push(card(step, view.lost));
            let forward = if at + 1 < steps.len() {
                json!({"type": "button", "id": "next", "primary": true, "text": "다음"})
            } else if goal.status == Status::Waiting {
                approve(true)
            } else {
                json!({"type": "button", "id": "next", "text": "다음", "disabled": true})
            };
            nodes.push(row(vec![
                json!({"type": "button", "id": "previous", "text": "이전", "disabled": at == 0}),
                forward,
            ]));
            if goal.status != Status::Approved {
                nodes.push(
                    json!({"type": "input", "id": "request", "multiline": true, "minLines": 2,
                                  "submit": "enter", "value": "",
                                  "placeholder": "이 부분에 수정 요청… (Enter로 Claude에 전달)"}),
                );
            }
        }
    }
    nodes.push(json!({"type": "separator"}));
    let list = steps.iter().enumerate().map(|(at, &index)| {
        let step = &review.steps[index];
        let (name, tone) = label(step.kind);
        let mut spans = vec![
            tag(format!("{name}  "), tone),
            json!({"text": step.title}),
        ];
        if step.fresh {
            spans.push(tag("  새로 바뀜", "warning"));
        }
        json!({"type": "box", "id": format!("step:{at}"), "click": true, "selected": view.at == Some(at),
               "children": [{"type": "text", "spans": spans}]})
    });
    nodes.push(json!({"type": "box", "gap": 2, "children": list.collect::<Vec<_>>()}));
    if !review.uncovered.is_empty() {
        let count = review.uncovered.len();
        nodes.push(toned(
            format!("리뷰에서 설명하지 않은 파일 {count}개"),
            "warning",
        ));
        let files = (review.uncovered.iter().enumerate())
            .map(|(at, file)| json!({"type": "link", "id": format!("file:{at}"), "text": file}));
        nodes.push(json!({"type": "box", "gap": 2, "children": files.collect::<Vec<_>>()}));
    }
    let at_end = view.at.is_some_and(|at| at + 1 == steps.len());
    if goal.status == Status::Waiting && !at_end {
        nodes.push(approve(false));
    }
}

fn approve(primary: bool) -> Value {
    json!({"type": "button", "id": "approve", "icon": "winc:check", "primary": primary, "text": "Goal 승인"})
}

fn card(step: &Step, lost: bool) -> Value {
    let (name, tone) = label(step.kind);
    let mut children = vec![
        json!({"type": "text", "spans": [tag(name, tone)]}),
        json!({"type": "heading", "text": step.title}),
        json!({"type": "markdown", "source": step.why}),
    ];
    if let Some(command) = &step.command {
        children.push(json!({"type": "code", "language": "shellscript", "text": command}));
    }
    if let Some(proof) = step.proof {
        children.push(match proof {
            Proof::Passed => toned("실행 기록 확인: 성공", "success"),
            Proof::Outdated => toned("성공했지만 그 뒤에 코드가 수정됨", "warning"),
            Proof::Failed => toned("실행 기록 확인: 실패", "error"),
            Proof::Unclear => toned(
                "실행했지만 성공 여부를 확인할 수 없음 (파이프 등)",
                "warning",
            ),
            Proof::Missing => toned("이 명령을 실행한 기록이 없음", "error"),
        });
    }
    if let Some(place) = &step.place {
        children.push(row(vec![
            json!({"type": "link", "id": "open", "text": position(place)}),
            json!({"type": "button", "id": "diff", "subtle": true, "text": "Diff 보기"}),
        ]));
        if lost {
            children.push(toned(
                "리뷰 이후 이 코드가 바뀌어 위치가 정확하지 않을 수 있음",
                "warning",
            ));
        }
    }
    json!({"type": "box", "id": "card", "style": "card", "gap": 10, "children": children})
}

fn requests(nodes: &mut Vec<Value>, requests: &[Feedback]) {
    if requests.is_empty() {
        return;
    }
    nodes.push(toned(
        format!("처리 대기 중인 수정 요청 {}개", requests.len()),
        "info",
    ));
    for request in requests {
        nodes.push(muted(format!("{} — {}", request.step, request.text)));
    }
}

fn timeline(events: &[Event]) -> Value {
    let from = events.len().saturating_sub(MAX_EVENTS);
    let start = events.first().map_or(0, |event| event.at);
    let rows = events[from..].iter().map(|event| {
        let name = match event.kind.as_str() {
            "prompt" => "요청",
            "reply" => "응답",
            "command" => "실행",
            "edit" => "수정",
            "subagent" => "서브에이전트",
            _ => "도구",
        };
        let minutes = (event.at - start) / 60;
        let line = event.text.lines().next().unwrap_or_default();
        let tone = if event.ok { "info" } else { "error" };
        json!({"type": "text", "spans": [
            {"text": format!("+{minutes}분  "), "dim": true},
            tag(format!("{name}{}  ", if event.ok { "" } else { " 실패" }), tone),
            {"text": goal_core::clip(line, 90)},
        ]})
    });
    json!({"type": "tabs", "id": "timeline", "kind": "disclosure",
           "titles": [format!("작업 타임라인 {}", events.len())],
           "children": [{"type": "box", "style": "rail", "gap": 4, "children": rows.collect::<Vec<_>>()}]})
}
