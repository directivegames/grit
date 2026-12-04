//! A merge, rebase, cherry-pick or revert that git stopped in: the banner
//! over the local changes with Continue, Skip and Abort, and the ways to
//! resolve a conflicted file.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use grit_core::conflict::{self, OpKind, Operation};
use grit_core::preview;

use super::RepoView;
use crate::changes_panel::{ChangesPanel, Resolve, resolve_labels};
use crate::confirm::{Question, confirm, describe_files};
use crate::diff_view::tint_header;

/// What Use mine or Use theirs keeps, in words, with git's name for the side.
fn side_tip(op: Option<&Operation>, mine: bool) -> String {
    let Some(op) = op else {
        return if mine {
            "Keeps the version in HEAD, git's \"ours\"".into()
        } else {
            "Keeps the incoming version, git's \"theirs\"".into()
        };
    };
    let (my_name, their_name) = op.side_names();
    match (op.kind, mine) {
        (OpKind::Rebase, true) => format!(
            "Keeps the version from your commit on {my_name}, the one being rebased. In a rebase git calls this side \"theirs\"."
        ),
        (OpKind::Rebase, false) => format!(
            "Keeps the version on {their_name}, the branch you rebase onto. In a rebase git calls this side \"ours\"."
        ),
        (_, true) => format!("Keeps the version on {my_name}, git's \"ours\"."),
        (_, false) => format!("Keeps the version from {their_name}, git's \"theirs\"."),
    }
}

impl RepoView {
    fn operation(&self, cx: &App) -> Option<Operation> {
        self.changes
            .as_ref()
            .and_then(|c| c.read(cx).operation().cloned())
    }

    /// The banner over Local changes while git is stopped part way, or
    /// while files are conflicted (as after a stash that did not apply cleanly).
    pub(super) fn render_conflict_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let changes = self.changes.as_ref()?.read(cx);
        let op = changes.operation().cloned();
        let left = changes.conflicted().len();
        if op.is_none() && left == 0 {
            return None;
        }
        let theme = cx.theme().clone();
        let files = if left == 1 {
            "1 conflicted file".to_string()
        } else {
            format!("{left} conflicted files")
        };
        let text = match (&op, left) {
            (Some(op), 0) if op.kind == OpKind::Merge => format!("{}: ready to commit", op.title()),
            (Some(op), 0) => format!("{}: ready to continue", op.title()),
            (Some(op), _) => format!("{}: {files}", op.title()),
            (None, _) => format!("{files}: resolve each one, then mark it as resolved"),
        };
        let color = if left > 0 {
            theme.danger
        } else {
            theme.warning
        };
        let busy = self.busy;
        Some(
            h_flex()
                .flex_none()
                .gap_2()
                .px_2()
                .py_1()
                .text_sm()
                .bg(color.opacity(0.10))
                .border_b_1()
                .border_color(theme.border)
                .child(div().flex_1().min_w_0().text_color(color).child(text))
                .when_some(op, |el, op| {
                    let continue_tip = match op.kind {
                        OpKind::Merge if left > 0 => {
                            "Resolve the conflicted files first".to_string()
                        }
                        OpKind::Merge => {
                            "Commits the merge with the message in the commit box".into()
                        }
                        _ if left > 0 => "Resolve the conflicted files first".into(),
                        OpKind::Rebase => {
                            "Commits this step and goes on with the rest of the rebase".into()
                        }
                        _ => "Commits with git's prepared message".into(),
                    };
                    el.when(op.kind.can_skip(), |el| {
                        el.child(
                            Button::new("op-skip")
                                .label("Skip")
                                .outline()
                                .small()
                                .tooltip("Drops this commit and goes on with the next")
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.ask_skip(window, cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new("op-abort")
                            .label("Abort")
                            .outline()
                            .small()
                            .tooltip("Puts everything back as it was before")
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.ask_abort(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("op-continue")
                            .label(if op.kind == OpKind::Merge {
                                "Commit merge"
                            } else {
                                "Continue"
                            })
                            .primary()
                            .small()
                            .tooltip(continue_tip)
                            .disabled(busy || left > 0)
                            .on_click(cx.listener(|this, _, _, cx| this.continue_operation(cx))),
                    )
                }),
        )
    }

    /// Finishes the stopped operation: commits a merge with the commit box's
    /// message, or runs `git <command> --continue`.
    fn continue_operation(&mut self, cx: &mut Context<Self>) {
        let (Some(op), Some(changes)) = (self.operation(cx), self.changes.clone()) else {
            return;
        };
        let message = if op.kind == OpKind::Merge {
            changes.read(cx).commit_message(cx)
        } else {
            String::new()
        };
        let done = match op.kind {
            OpKind::Merge => format!("Merged {}", op.other),
            OpKind::Rebase => format!(
                "Continued rebasing {}",
                op.head.as_deref().unwrap_or("HEAD")
            ),
            OpKind::CherryPick => format!("Cherry-picked {}", op.other),
            OpKind::Revert => format!("Reverted {}", op.other),
        };
        let used = message.clone();
        self.run_git_then(
            None,
            done.into(),
            cx,
            move |path| conflict::continue_op(path, op.kind, &message),
            move |this, cx| {
                // The message went into the commit: let the box clear once
                // the merge is done.
                if let Some(changes) = &this.changes {
                    changes.update(cx, |c, _| c.message_used(used));
                }
            },
        );
    }

    fn ask_abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(op) = self.operation(cx) else { return };
        let head = op.head.clone().unwrap_or_else(|| "HEAD".into());
        let (title, body) = match op.kind {
            OpKind::Merge => (
                format!("Abort merging {}?", op.other),
                format!(
                    "{head} and the work folder go back to how they were before the merge. Conflict resolutions made so far are lost."
                ),
            ),
            OpKind::Rebase => (
                format!("Abort rebasing {head}?"),
                format!(
                    "{head} goes back to where it was before the rebase, with its old commits. Commits already rebased and conflict resolutions are dropped."
                ),
            ),
            OpKind::CherryPick => (
                format!("Abort cherry-picking {}?", op.other),
                format!(
                    "{head} and the work folder go back to how they were before the cherry-pick. Conflict resolutions made so far are lost."
                ),
            ),
            OpKind::Revert => (
                format!("Abort reverting {}?", op.other),
                format!(
                    "{head} and the work folder go back to how they were before the revert. Conflict resolutions made so far are lost."
                ),
            ),
        };
        let view = cx.entity().downgrade();
        let kind = op.kind;
        confirm(
            Question {
                title: title.into(),
                body: body.into(),
                ok: "Abort".into(),
                danger: true,
            },
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.run_git(None, "Aborted".into(), cx, move |path| {
                        conflict::abort_op(path, kind)
                    })
                });
            },
        );
    }

    fn ask_skip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(op) = self.operation(cx) else { return };
        let what = match op.kind {
            OpKind::Rebase => "the commit being rebased now".to_string(),
            _ => op.other.clone(),
        };
        let view = cx.entity().downgrade();
        let kind = op.kind;
        confirm(
            Question {
                title: "Skip this commit?".into(),
                body: format!("Drops {what} and its changes, with any conflict resolutions, and goes on with the next commit.").into(),
                ok: "Skip".into(),
                danger: true,
            },
            window,
            cx,
            move |_, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.run_git(None, "Skipped the commit".into(), cx, move |path| {
                        conflict::skip_op(path, kind)
                    })
                });
            },
        );
    }

    /// Resolves conflicted `paths` as asked from the file list or the diff.
    pub(super) fn on_resolve(
        &mut self,
        how: Resolve,
        paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let op = self.operation(cx);
        let what = describe_files(&paths);
        match how {
            Resolve::Mark => self.run_git(
                None,
                format!("Marked {what} as resolved").into(),
                cx,
                move |path| conflict::mark_resolved(path, &paths),
            ),
            Resolve::MergeTool => {
                let tool = self
                    .changes
                    .as_ref()
                    .and_then(|c| c.read(cx).merge_tool().map(str::to_string));
                let Some(file) = paths.into_iter().next() else {
                    return;
                };
                if tool.is_some() {
                    let done = format!("The merge tool resolved {file}");
                    self.run_git(None, done.into(), cx, move |path| {
                        conflict::run_merge_tool(path, &file)
                    });
                } else {
                    cx.open_with_system(&preview::work_file(&self.path, &file));
                }
            }
            Resolve::Mine | Resolve::Theirs => {
                let mine = how == Resolve::Mine;
                let side = conflict::git_side(op.as_ref().map(|o| o.kind), mine);
                let (mine_label, theirs_label) = resolve_labels(op.as_ref());
                let label = if mine { mine_label } else { theirs_label };
                let word = if mine { "mine" } else { "theirs" };
                let view = cx.entity().downgrade();
                confirm(
                    Question {
                        title: format!("{label} for {what}?").into(),
                        body: format!(
                            "{} {what} is marked as resolved. Edits you made to it are lost.",
                            side_tip(op.as_ref(), mine)
                        )
                        .into(),
                        ok: "Use it".into(),
                        danger: true,
                    },
                    window,
                    cx,
                    move |_, cx| {
                        let paths = paths.clone();
                        let done = format!("Resolved {} using {word}", describe_files(&paths));
                        let _ = view.update(cx, |this, cx| {
                            this.run_git(None, done.into(), cx, move |path| {
                                conflict::take_side(path, &paths, side)
                            })
                        });
                    },
                );
            }
        }
    }

    /// The diff of a conflicted file, under buttons that resolve it.
    pub(super) fn render_conflict_pane(
        &self,
        changes: &Entity<ChangesPanel>,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let diff = changes.read(cx).diff();
        v_flex()
            .size_full()
            .child(
                tint_header(h_flex(), focused, &theme)
                    .flex_none()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .px_1p5()
                            .rounded_sm()
                            .text_xs()
                            .bg(theme.danger.opacity(0.15))
                            .text_color(theme.danger)
                            .child("Conflicted"),
                    )
                    .child(div().flex_1())
                    .child(self.conflict_buttons(changes, cx)),
            )
            .child(div().flex_1().min_h_0().child(diff))
            .into_any_element()
    }

    /// The buttons over the diff of a conflicted file. They act on the
    /// picked conflicted files.
    fn conflict_buttons(&self, changes: &Entity<ChangesPanel>, cx: &mut Context<Self>) -> Div {
        let panel = changes.read(cx);
        let op = panel.operation().cloned();
        let has_tool = panel.merge_tool().is_some();
        let paths = {
            let picked = panel.marked_conflicted();
            match panel.selection() {
                Some((_, path)) if !picked.iter().any(|p| p == path) => vec![path.to_string()],
                _ => picked,
            }
        };
        let busy = self.busy;
        let button = |id: &'static str, label: &str, tip: String, how: Resolve| {
            let paths = paths.clone();
            Button::new(id)
                .label(label.to_string())
                .outline()
                .small()
                .tooltip(tip)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.on_resolve(how, paths.clone(), window, cx)
                }))
        };
        let (tool_label, tool_tip) = if has_tool {
            (
                "Merge tool",
                "Opens git's merge tool on this file".to_string(),
            )
        } else {
            (
                "Open",
                "Opens the file in its app to edit the conflict markers. Set merge.tool to use a merge tool.".to_string(),
            )
        };
        h_flex()
            .gap_2()
            .child(button(
                "use-mine",
                "Use mine",
                side_tip(op.as_ref(), true),
                Resolve::Mine,
            ))
            .child(button(
                "use-theirs",
                "Use theirs",
                side_tip(op.as_ref(), false),
                Resolve::Theirs,
            ))
            .child(button(
                "merge-tool",
                tool_label,
                tool_tip,
                Resolve::MergeTool,
            ))
            .child(button(
                "mark-resolved",
                "Mark resolved",
                "Stages the file as it is now".into(),
                Resolve::Mark,
            ))
    }
}
