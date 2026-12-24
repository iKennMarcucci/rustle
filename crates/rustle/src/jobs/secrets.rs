use futures::channel::oneshot;
use gpui::App;
use rustle_core::format::job_keychain_label;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{Secret, SecretError, SecretId, SecretProblem};
use rustle_jobs::{Job, JobUid, Variable};

use crate::remote::center::{Keychain, SecretChange};

pub type SecretChanges = Vec<(String, SecretChange)>;

pub type ReadFailure = (String, Option<SecretError>);

/// Decides what the Keychain must do for a job's secrets after an edit.
///
/// # Arguments
/// * `before` - The variables as saved, empty for a new job.
/// * `job` - The job to save; `stored` marks the secrets kept in the Keychain.
/// * `typed` - The value typed for a variable, empty when none.
///
/// # Returns
/// The writes and removals, by variable name.
///
/// # Errors
/// The problem of a typed value that cannot be stored.
pub fn secret_changes(
    before: &[Variable],
    job: &Job,
    typed: impl Fn(&str) -> String,
) -> Result<SecretChanges, SecretProblem> {
    let after = &job.variables;
    let kept = |name: &str| {
        after.iter().any(|variable| {
            job.same_variable(&variable.name, name) && variable.secret && variable.stored
        })
    };
    let mut changes = Vec::new();
    for variable in after
        .iter()
        .filter(|variable| variable.secret && variable.stored)
    {
        let value = typed(&variable.name);
        if !value.is_empty() {
            changes.push((
                variable.name.clone(),
                SecretChange::Set(Secret::from_text(&value)?),
            ));
        }
    }
    for variable in before
        .iter()
        .filter(|variable| variable.secret && variable.stored)
    {
        if !kept(&variable.name) {
            changes.push((variable.name.clone(), SecretChange::Remove));
        }
    }
    Ok(changes)
}

/// Marks as not stored the secrets whose value is still to be written.
///
/// # Arguments
/// * `job` - The job to save.
/// * `changes` - The Keychain changes that follow the save.
///
/// # Returns
/// The job as it may be saved before the Keychain answers.
pub fn before_writes(mut job: Job, changes: &[(String, SecretChange)]) -> Job {
    for variable in &mut job.variables {
        let pending = changes
            .iter()
            .any(|(name, change)| *name == variable.name && matches!(change, SecretChange::Set(_)));
        if pending {
            variable.stored = false;
        }
    }
    job
}

/// Lists the secret variables a run still needs values for.
///
/// # Arguments
/// * `job` - The job.
/// * `values` - The values it already has.
///
/// # Returns
/// The variables to read from the Keychain, then the ones with nothing stored.
pub fn needed_secrets(job: &Job, values: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let (stored, missing): (Vec<Variable>, Vec<Variable>) = job
        .variables()
        .into_iter()
        .filter(|variable| variable.secret)
        .filter(|variable| !values.iter().any(|(name, _)| *name == variable.name))
        .partition(|variable| variable.stored);
    let names = |variables: Vec<Variable>| variables.into_iter().map(|variable| variable.name);
    (names(stored).collect(), names(missing).collect())
}

/// Applies a job's secret changes on the Keychain thread.
///
/// # Arguments
/// * `store` - The Keychain adapter.
/// * `job` - The job's id.
/// * `job_name` - The job's name, for the items' labels.
/// * `changes` - The writes and removals.
///
/// # Returns
/// Each change with its outcome, in order.
pub fn write_secrets(
    store: &dyn SecretStore,
    job: &JobUid,
    job_name: &str,
    changes: SecretChanges,
) -> Vec<(String, SecretChange, Result<(), SecretError>)> {
    changes
        .into_iter()
        .map(|(name, change)| {
            let id = SecretId::job_variable(&job.to_string(), &name);
            let result = match &change {
                SecretChange::Set(secret) => {
                    store.set(&id, secret, &job_keychain_label(job_name, &name))
                }
                SecretChange::Remove => store.delete(&id).map(|_| ()),
                SecretChange::Keep => Ok(()),
            };
            (name, change, result)
        })
        .collect()
}

/// Reads the stored values of a job's secrets on the Keychain thread.
///
/// # Arguments
/// * `store` - The Keychain adapter.
/// * `job` - The job's id.
/// * `names` - The secret variables.
///
/// # Returns
/// The values read, and each variable that could not be read with why.
pub fn read_secrets(
    store: &dyn SecretStore,
    job: &JobUid,
    names: &[String],
) -> (Vec<(String, String)>, Vec<ReadFailure>) {
    let mut values = Vec::new();
    let mut failures = Vec::new();
    for name in names {
        let read = store
            .get(&SecretId::job_variable(&job.to_string(), name))
            .and_then(|secret| match secret {
                Some(secret) => String::from_utf8(secret.expose().to_vec())
                    .map(Some)
                    .map_err(|_| SecretError::Invalid),
                None => Ok(None),
            });
        match read {
            Ok(Some(value)) => values.push((name.clone(), value)),
            Ok(None) => failures.push((name.clone(), None)),
            Err(error) => failures.push((name.clone(), Some(error))),
        }
    }
    (values, failures)
}

/// Removes every Keychain item a job's secret variables may have.
///
/// # Arguments
/// * `store` - The Keychain adapter.
/// * `job` - The job's id.
/// * `names` - The job's secret variables.
///
/// # Errors
/// The first refusal or failure; an unavailable Keychain holds nothing to remove.
pub fn remove_secrets(
    store: &dyn SecretStore,
    job: &JobUid,
    names: &[String],
) -> Result<(), SecretError> {
    for name in names {
        match store.delete(&SecretId::job_variable(&job.to_string(), name)) {
            Ok(_) | Err(SecretError::Unavailable) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Queues work on the Keychain thread, answering `Unavailable` when no worker runs.
///
/// # Arguments
/// * `cx` - Application context.
/// * `fallback` - The answer when the Keychain cannot be reached.
/// * `work` - The work, given the adapter.
///
/// # Returns
/// The pending answer.
pub fn on_keychain<T: Send + 'static>(
    cx: &App,
    fallback: T,
    work: impl FnOnce(&dyn SecretStore) -> T + Send + 'static,
) -> impl std::future::Future<Output = T> + 'static {
    let answer: Option<oneshot::Receiver<T>> = Keychain::ask(cx, work);
    async move {
        match answer {
            Some(answer) => answer.await.unwrap_or(fallback),
            None => fallback,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use rustle_core::secret::{MemorySecrets, Service};
    use rustle_jobs::{Step, StepShell};

    struct CaselessSecrets(MemorySecrets);

    impl SecretStore for CaselessSecrets {
        fn get(&self, id: &SecretId) -> Result<Option<Secret>, SecretError> {
            self.0.get(&caseless(id))
        }

        fn exists(&self, id: &SecretId) -> Result<bool, SecretError> {
            self.0.exists(&caseless(id))
        }

        fn set(&self, id: &SecretId, secret: &Secret, label: &str) -> Result<(), SecretError> {
            self.0.set(&caseless(id), secret, label)
        }

        fn delete(&self, id: &SecretId) -> Result<bool, SecretError> {
            self.0.delete(&caseless(id))
        }

        fn delete_all(&self, service: Service) -> Result<usize, SecretError> {
            self.0.delete_all(service)
        }
    }

    /// Names an item as Windows does, which does not look at the case.
    ///
    /// # Arguments
    /// * `id` - The item.
    ///
    /// # Returns
    /// The id of the item it stands for.
    fn caseless(id: &SecretId) -> SecretId {
        SecretId {
            service: id.service,
            account: id.account.to_lowercase(),
        }
    }

    fn secret(name: &str, stored: bool) -> Variable {
        Variable {
            secret: true,
            stored,
            ..Variable::named(name)
        }
    }

    fn job(variables: Vec<Variable>) -> Job {
        Job {
            uid: JobUid::from_bytes([7; 16]),
            name: "Deploy".to_string(),
            description: String::new(),
            shell: None,
            steps: vec![Step::new("deploy {{target}} {{token}} {{key}}")],
            variables,
            env: Vec::new(),
            cwd: String::new(),
            mode: rustle_jobs::Mode::Visible,
            schedule: rustle_jobs::Schedule::Off,
            created_ms: 0,
            updated_ms: 0,
        }
    }

    fn typed(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> String {
        move |name| {
            pairs
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| value.to_string())
                .unwrap_or_default()
        }
    }

    #[test]
    fn typed_values_are_written_kept_ones_left_and_dropped_ones_removed() {
        let before = vec![
            secret("token", true),
            secret("key", true),
            secret("old", true),
        ];
        let after = job(vec![
            Variable::named("target"),
            secret("token", true),
            secret("key", false),
            secret("new", true),
        ]);
        let changes = secret_changes(&before, &after, typed(&[("new", "s3cret-value")])).unwrap();
        assert_eq!(
            changes,
            vec![
                (
                    "new".to_string(),
                    SecretChange::Set(Secret::from_text("s3cret-value").unwrap())
                ),
                ("key".to_string(), SecretChange::Remove),
                ("old".to_string(), SecretChange::Remove),
            ]
        );
        let replaced =
            secret_changes(&before, &job(before.clone()), typed(&[("token", "fresh")])).unwrap();
        assert_eq!(
            replaced,
            vec![(
                "token".to_string(),
                SecretChange::Set(Secret::from_text("fresh").unwrap())
            )]
        );
        assert_eq!(
            secret_changes(&[], &after, typed(&[("new", "two\nlines")])),
            Err(SecretProblem::Multiline)
        );
        let plain = job(vec![Variable {
            stored: true,
            ..Variable::named("token")
        }]);
        assert_eq!(
            secret_changes(&before[..1], &plain, typed(&[])).unwrap(),
            vec![("token".to_string(), SecretChange::Remove)]
        );
    }

    #[test]
    fn a_name_in_another_case_keeps_its_secret_where_the_system_ignores_case() {
        let uid = JobUid::from_bytes([7; 16]);
        let value = |text: &str| SecretChange::Set(Secret::from_text(text).unwrap());
        let before = [secret("token", true)];
        let mut renamed = job(vec![secret("TOKEN", true)]);
        renamed.shell = Some(StepShell::PowerShell);
        for (written, expected) in [("fresh", "fresh"), ("", "first")] {
            let store = CaselessSecrets(MemorySecrets::new());
            let first = vec![("token".to_string(), value("first"))];
            write_secrets(&store, &uid, "Deploy", first);
            let changes = secret_changes(&before, &renamed, |_| written.to_string()).unwrap();
            write_secrets(&store, &uid, "Deploy", changes);
            let (values, failures) = read_secrets(&store, &uid, &["TOKEN".to_string()]);
            assert_eq!(values, [("TOKEN".to_string(), expected.to_string())]);
            assert!(failures.is_empty());
        }
        renamed.shell = None;
        assert_eq!(
            secret_changes(&before, &renamed, |_| "fresh".to_string()).unwrap(),
            [
                ("TOKEN".to_string(), value("fresh")),
                ("token".to_string(), SecretChange::Remove),
            ]
        );
    }

    #[test]
    fn a_job_is_saved_unstored_until_its_new_secrets_are_written() {
        let saved = before_writes(
            job(vec![secret("token", true), secret("key", true)]),
            &[
                (
                    "token".to_string(),
                    SecretChange::Set(Secret::from_text("x").unwrap()),
                ),
                ("other".to_string(), SecretChange::Remove),
            ],
        );
        let flags: Vec<bool> = saved.variables.iter().map(|v| v.stored).collect();
        assert_eq!(flags, [false, true]);
    }

    #[test]
    fn a_run_reads_stored_secrets_and_lacks_the_rest() {
        let job = job(vec![secret("token", true), secret("key", false)]);
        let values = vec![("target".to_string(), "prod".to_string())];
        assert_eq!(
            needed_secrets(&job, &values),
            (vec!["token".to_string()], vec!["key".to_string()])
        );
        let typed = vec![("key".to_string(), "typed".to_string())];
        assert_eq!(
            needed_secrets(&job, &typed),
            (vec!["token".to_string()], Vec::new())
        );
    }

    #[test]
    fn secrets_are_written_read_and_removed_under_the_job() {
        let memory = MemorySecrets::new();
        let uid = JobUid::from_bytes([7; 16]);
        let set = |value: &str| SecretChange::Set(Secret::from_text(value).unwrap());
        let outcomes = write_secrets(
            &memory,
            &uid,
            "Deploy",
            vec![
                ("token".to_string(), set("t0ken-value")),
                ("key".to_string(), set("k3y-value")),
            ],
        );
        assert!(outcomes.iter().all(|(_, _, result)| result.is_ok()));
        let id = SecretId::job_variable(&uid.to_string(), "token");
        assert_eq!(
            memory.label(&id).as_deref(),
            Some("Rustle — Deploy · token")
        );
        let names = ["token".to_string(), "key".to_string(), "gone".to_string()];
        let (values, failures) = read_secrets(&memory, &uid, &names);
        assert_eq!(
            values,
            vec![
                ("token".to_string(), "t0ken-value".to_string()),
                ("key".to_string(), "k3y-value".to_string()),
            ]
        );
        assert_eq!(failures, vec![("gone".to_string(), None)]);
        memory.fail_with(Some(SecretError::Denied));
        let (values, failures) = read_secrets(&memory, &uid, &names[..1]);
        assert!(values.is_empty());
        assert_eq!(
            failures,
            vec![("token".to_string(), Some(SecretError::Denied))]
        );
        assert_eq!(
            remove_secrets(&memory, &uid, &names),
            Err(SecretError::Denied)
        );
        memory.fail_with(Some(SecretError::Unavailable));
        assert_eq!(remove_secrets(&memory, &uid, &names), Ok(()));
        memory.fail_with(None);
        assert_eq!(memory.len(), 2);
        let removed = write_secrets(
            &memory,
            &uid,
            "Deploy",
            vec![("key".to_string(), SecretChange::Remove)],
        );
        assert_eq!(removed[0].2, Ok(()));
        assert_eq!(remove_secrets(&memory, &uid, &names), Ok(()));
        assert!(memory.is_empty());
    }
}
