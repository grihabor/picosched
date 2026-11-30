use std::path::Path;
use std::sync::Arc;

use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};

/// id (uuid4 string) -> bash command
const JOB_COMMANDS: TableDefinition<&str, &str> = TableDefinition::new("job_commands");
/// id (uuid4 string) -> job status string
const JOB_STATUSES: TableDefinition<&str, &str> = TableDefinition::new("job_statuses");

#[derive(Debug)]
pub struct Job {
    pub id: String,
    pub command: String,
    pub status: String,
}

#[derive(Clone)]
pub struct Store {
    db: Arc<Database>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, redb::Error> {
        let db = Database::create(path)?;
        // Ensure tables exist up front so read txns never fail on a fresh db.
        let write = db.begin_write()?;
        {
            write.open_table(JOB_COMMANDS)?;
            write.open_table(JOB_STATUSES)?;
        }
        write.commit()?;
        Ok(Self { db: Arc::new(db) })
    }

    /// Insert a new job with its command and initial status in a single txn.
    pub fn insert_job(&self, id: &str, command: &str, status: &str) -> Result<(), redb::Error> {
        let write = self.db.begin_write()?;
        {
            let mut commands = write.open_table(JOB_COMMANDS)?;
            commands.insert(id, command)?;
            let mut statuses = write.open_table(JOB_STATUSES)?;
            statuses.insert(id, status)?;
        }
        write.commit()?;
        Ok(())
    }

    pub fn set_status(&self, id: &str, status: &str) -> Result<(), redb::Error> {
        let write = self.db.begin_write()?;
        {
            let mut statuses = write.open_table(JOB_STATUSES)?;
            statuses.insert(id, status)?;
        }
        write.commit()?;
        Ok(())
    }

    pub fn get_job(&self, id: &str) -> Result<Option<Job>, redb::Error> {
        let read = self.db.begin_read()?;
        let commands = read.open_table(JOB_COMMANDS)?;
        let command = match commands.get(id)? {
            Some(v) => v.value().to_string(),
            None => return Ok(None),
        };
        let statuses = read.open_table(JOB_STATUSES)?;
        let status = statuses
            .get(id)?
            .map(|v| v.value().to_string())
            .unwrap_or_else(|| "unknown".to_string());
        Ok(Some(Job {
            id: id.to_string(),
            command,
            status,
        }))
    }

    pub fn list_jobs(&self) -> Result<Vec<Job>, redb::Error> {
        let read = self.db.begin_read()?;
        let commands = read.open_table(JOB_COMMANDS)?;
        let statuses = read.open_table(JOB_STATUSES)?;

        let mut jobs = Vec::new();
        for entry in commands.iter()? {
            let (id, command) = entry?;
            let id = id.value().to_string();
            let status = statuses
                .get(id.as_str())?
                .map(|v| v.value().to_string())
                .unwrap_or_else(|| "unknown".to_string());
            jobs.push(Job {
                command: command.value().to_string(),
                id,
                status,
            });
        }
        Ok(jobs)
    }
}
