//! The bounded shapes a job request and a job record must have.
//!
//! Every check is closed and fieldless on failure: a rejection says nothing about the value that
//! was rejected, and a record that violates its state invariants is refused before it is written.

use super::{
    job_id_for, JobError, JobRecord, JobState, JOB_ID_LEN, JOB_ID_PREFIX, MAX_ARGS, MAX_ARG_BYTES,
    MAX_PROJECT_BYTES, MAX_REQUEST_ID_BYTES, MAX_SUMMARY_BYTES,
};

pub(super) fn validate_request_id(value: &str) -> Result<(), JobError> {
    if value.is_empty()
        || value.len() > MAX_REQUEST_ID_BYTES
        || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
    {
        return Err(JobError::InvalidRequest);
    }
    Ok(())
}

/// The bounded lowercase id shape the work config accepts for a project.
pub(super) fn valid_project(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROJECT_BYTES
        && value != "."
        && value != ".."
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

pub(super) fn validate_project(value: &str) -> Result<(), JobError> {
    if valid_project(value) {
        Ok(())
    } else {
        Err(JobError::InvalidRequest)
    }
}

pub(super) fn validate_arguments(arguments: &[String]) -> Result<(), JobError> {
    if arguments.len() > MAX_ARGS {
        return Err(JobError::InvalidRequest);
    }
    for argument in arguments {
        if argument.len() > MAX_ARG_BYTES || argument.chars().any(char::is_control) {
            return Err(JobError::InvalidRequest);
        }
    }
    Ok(())
}

pub(super) fn validate_summary(summary: &str) -> Result<(), JobError> {
    if summary.len() > MAX_SUMMARY_BYTES || summary.chars().any(char::is_control) {
        return Err(JobError::InvalidRequest);
    }
    Ok(())
}

pub(super) fn valid_job_id(job_id: &str) -> bool {
    job_id.len() == JOB_ID_LEN
        && job_id.starts_with(JOB_ID_PREFIX)
        && job_id[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn valid_record(record: &JobRecord) -> bool {
    validate_request_id(&record.request_id).is_ok()
        && valid_project(&record.project)
        && valid_hash(&record.normalized_args_hash)
        && record.job_id == job_id_for(&record.request_id)
        && (record.pid.is_some() || record.pid_start_ticks.is_none())
        && record.summary.as_deref().is_none_or(|summary| {
            summary.len() <= MAX_SUMMARY_BYTES && !summary.chars().any(char::is_control)
        })
        && match record.state {
            JobState::Queued => {
                record.started_at.is_none()
                    && record.finished_at.is_none()
                    && record.exit_code.is_none()
                    && record.summary.is_none()
                    && record.pid.is_none()
                    && record.pid_start_ticks.is_none()
            }
            JobState::Running => {
                record.started_at.is_some()
                    && record.pid.is_some()
                    && record.finished_at.is_none()
                    && record.exit_code.is_none()
                    && record.summary.is_none()
            }
            JobState::Succeeded | JobState::Failed | JobState::Cancelled | JobState::Unknown => {
                record.finished_at.is_some()
            }
        }
}

#[cfg(unix)]
pub(super) fn running_is_live(record: &JobRecord) -> bool {
    let (Some(pid), Some(ticks)) = (record.pid, record.pid_start_ticks) else {
        return false;
    };
    super::process_start_ticks(pid) == Some(ticks)
}

#[cfg(not(unix))]
pub(super) fn running_is_live(_record: &JobRecord) -> bool {
    false
}
