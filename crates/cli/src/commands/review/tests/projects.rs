//! Review traversal under independent project configurations.

use serde_json::json;

use super::super::{Answer, session};
use super::support::{Repo, Script, local};
use crate::cli::DocumentArg;
use crate::exit;
use crate::workspace::Workspace;

/// Each traversed project uses its own context and announces a default fallback.
#[test]
fn traverses_nested_projects_with_context_fallback() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	repo.write(
		".source-sentry/source-sentry.yaml",
		"version: 1\ndefine:\n  contexts:\n    production:\n      fallback: fail\n",
	);
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("app/b.md", "# Nested\n");
	repo.write(
		"app/source-sentry.lock",
		r#"{"schema":1,"documents":{"b.md":{}},"retired":{}}"#,
	);
	repo.commit();
	let mut args = repo.args(&[]);
	args.context = "production".to_owned();
	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Yes]);
	session::run(&repo.workspace(), &args, &mut script).unwrap();
	assert_eq!(script.shown, [local("docs/a.md"), local("app/b.md")]);
	assert!(
		script.messages[0].contains("Project app")
			&& script.messages[0].contains("own `default`")
	);
}

/// One remote identity in two projects' owner lockfiles is a double claim,
/// which stops the review as any other integrity error does.
#[test]
fn a_remote_identity_in_two_projects_stops_the_review() {
	let repo = Repo::new(json!({}));
	let lock = r#"{"schema":1,"documents":{"abstract:same":{}},"retired":{}}"#;
	repo.write(".source-sentry/remotes/team.lock", lock);
	repo.write(
		"app/.source-sentry/source-sentry.yaml",
		"version: 1
",
	);
	repo.write("app/.source-sentry/remotes/team.lock", lock);
	repo.commit();
	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Yes]);
	let error = repo.run(&[], &mut script).unwrap_err();
	assert_eq!(error.code, 3);
	assert!(
		error.message.contains(
			"double-claim: `abstract:same` is claimed 2 times: in .source-sentry/remotes/team.lock"
		),
		"{}",
		error.message
	);
	assert_eq!(script.shown, []);
	for file in [
		".source-sentry/remotes/team.lock",
		"app/.source-sentry/remotes/team.lock",
	] {
		assert_eq!(repo.read(file), lock);
	}
}

/// An upstream in another project precedes its dependent within an outcome.
#[test]
fn cross_project_upstreams_are_reviewed_before_dependents() {
	let repo = Repo::new(json!({"docs/a.md": {"sources":[{"path":"/z/up.md"}]}}));
	repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("z/up.md", "# Upstream\n");
	repo.write("z/code.rs", "code\n");
	repo.write("z/source-sentry.lock", r#"{"schema":1,"documents":{"up.md":{"sources":[{"path":"/code.rs"}]}},"retired":{}}"#);
	repo.commit();
	let mut script = Script::answers(&repo, &[Answer::Yes, Answer::Yes]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("z/up.md"), local("docs/a.md")]);
}

/// A reread does not propagate, but dependencies still order equal outcomes.
#[test]
fn a_reread_only_upstream_in_another_project_comes_first() {
	let schedule =
		json!({"reread":{"dtstart":"2026-01-01","rrule":"FREQ=MONTHLY"}});
	let repo = Repo::new(json!({
		"docs/a.md": {"sources":[{"path":"/z/up.md"}],"schedule":schedule},
	}));
	repo.write("z/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("z/up.md", "# Upstream\n");
	repo.write(
		"z/source-sentry.lock",
		&json!({"schema":1,"documents":{"up.md":{
			"schedule":schedule,
			"reviewed":{"at":"2026-10-02T10:00:00Z","by":"Earlier Reviewer"}
		}},"retired":{}})
		.to_string(),
	);
	repo.commit();
	repo.attest("docs/a.md");
	repo.commit();

	let mut script = Script::answers(&repo, &[Answer::Next, Answer::Next]);
	repo.run(&[], &mut script).unwrap();
	assert_eq!(script.shown, [local("z/up.md"), local("docs/a.md")]);
	assert!(
		script
			.displays
			.iter()
			.all(|show| show.contains("reread-overdue"))
	);
}

/// A declaration left outside its project stops the review with the advice
/// that `check` gives, once: a command that runs where it was printed.
#[test]
fn a_stranded_declaration_stops_the_review_with_a_runnable_command() {
	let repo = Repo::new(json!({"app/a guide.md": {}}));
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write(
		"app/source-sentry.lock",
		r#"{"schema":1,"documents":{},"retired":{}}"#,
	);
	repo.commit();

	let mut script = Script::answers(&repo, &[]);
	let error = repo.run(&[], &mut script).unwrap_err();

	assert_eq!(error.code, 3);
	assert_eq!(
		error.message.matches("outside-authority").count(),
		1,
		"{}",
		error.message
	);
	let arguments = format!(
		"track {} --from lockfile:. --to lockfile:app`",
		crate::quote::shell_word("app/a guide.md")
	);
	assert!(error.message.contains(&arguments), "{}", error.message);
	assert_eq!(script.shown, []);
}

/// A named document that the session does not traverse is refused with where
/// it is tracked, and only one that nothing tracks is called untracked.
#[test]
fn a_document_outside_the_traversal_is_refused_with_its_project() {
	let repo = Repo::new(json!({"docs/a.md": {}}));
	repo.write("docs/untracked.md", "# Untracked\n");
	repo.write("app/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write(
		"app/.source-sentry/remotes/team.lock",
		r#"{"schema":1,"documents":{"abstract:video":{}},"retired":{}}"#,
	);
	repo.write("other/.source-sentry/source-sentry.yaml", "version: 1\n");
	repo.write("other/b.md", "# Sibling\n");
	repo.write(
		"other/source-sentry.lock",
		r#"{"schema":1,"documents":{"b.md":{}},"retired":{}}"#,
	);
	repo.commit();
	let root = repo.directory.path();
	let local = |path: &str| DocumentArg::Path(root.join(path));
	let remote = DocumentArg::Remote("abstract:video".parse().unwrap());

	for (start, document, tracked, detail) in [
		("app", local("docs/a.md"), true, "source-sentry.lock:1)"),
		(
			"app",
			local("other/b.md"),
			true,
			"other/source-sentry.lock:1)",
		),
		("", remote, true, "app/.source-sentry/remotes/team.lock:1)"),
		(
			"app",
			local("docs/untracked.md"),
			false,
			"with `track` first",
		),
		("", local("docs/untracked.md"), false, "with `track` first"),
		(
			"app",
			local("Docs/a.md"),
			false,
			"the tracked spelling is `../docs/a.md`",
		),
	] {
		let workspace = Workspace::open(Some(&root.join(start))).unwrap();
		let mut args = repo.args(&[]);
		args.documents = vec![document];
		let mut script = Script::answers(&repo, &[Answer::Quit]);
		let failure = session::run(&workspace, &args, &mut script).unwrap_err();

		let message = &failure.message;
		assert_eq!(failure.code, exit::REFUSED, "{message}");
		assert_eq!(
			message.contains("is tracked in another project ("),
			tracked,
			"{message}"
		);
		assert_eq!(message.contains("is not tracked"), !tracked, "{message}");
		assert!(message.contains(detail), "{message}");
		assert_eq!(script.shown, []);
	}
}
