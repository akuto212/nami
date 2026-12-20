//! One reconciliation task per account. A watch channel retains only the latest request.
use crate::{
    jellyfin::{Error, Result, Session},
    storage::{Catalog, Database},
};
use std::{collections::HashSet, time::Duration};
use tokio::{sync::watch, task::JoinHandle, time::timeout};

#[derive(Clone)]
struct Request {
    revision: u64,
    enabled: Option<HashSet<String>>,
}
#[derive(Clone, Copy, Debug)]
pub enum Status {
    Running(u64),
    Finished(u64, Result<()>),
}

pub struct Synchronizer {
    requests: watch::Sender<Request>,
    status: watch::Receiver<Status>,
    worker: JoinHandle<()>,
    libraries: watch::Receiver<Vec<(String, String)>>,
}
impl Synchronizer {
    pub fn start(db: Database, session: Session, enabled: Option<HashSet<String>>) -> Result<Self> {
        if db.scope() != session.account().scope() {
            return Err(Error::Denied);
        }
        let (requests, mut rx) = watch::channel(Request {
            revision: 1,
            enabled,
        });
        let (tx, status) = watch::channel(Status::Running(1));
        let (available, libraries) = watch::channel(Vec::new());
        let worker = tokio::spawn(async move {
            loop {
                let request = rx.borrow_and_update().clone();
                tx.send_replace(Status::Running(request.revision));
                let result = reconcile(&db, &session, &request, rx.clone(), &available).await;
                tx.send_replace(Status::Finished(request.revision, result));
                if result == Err(Error::Expired) {
                    break;
                }
                if let Ok(Err(_)) = timeout(Duration::from_secs(900), rx.changed()).await {
                    break;
                }
            }
        });
        Ok(Self {
            requests,
            status,
            worker,
            libraries,
        })
    }
    pub fn libraries(&self) -> Vec<(String, String)> {
        self.libraries.borrow().clone()
    }
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }
    pub fn refresh(&self) -> u64 {
        self.requests.send_modify(|r| r.revision += 1);
        self.requests.borrow().revision
    }
    pub fn select(&self, ids: HashSet<String>) -> u64 {
        self.requests.send_modify(|r| {
            r.revision += 1;
            r.enabled = Some(ids)
        });
        self.requests.borrow().revision
    }
    pub async fn wait(&self, revision: u64) -> Result<()> {
        let mut rx = self.status.clone();
        loop {
            if let Status::Finished(n, result) = *rx.borrow_and_update()
                && (n >= revision || result == Err(Error::Expired))
            {
                return result;
            }
            rx.changed().await.map_err(|_| Error::Cancelled)?;
        }
    }
}
impl Drop for Synchronizer {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

fn current(rx: &watch::Receiver<Request>) -> Result<()> {
    if matches!(rx.has_changed(), Ok(false)) {
        Ok(())
    } else {
        Err(Error::Cancelled)
    }
}
fn check_page(offset: usize, n: usize, total: usize, expected: &mut Option<usize>) -> Result<bool> {
    if *expected.get_or_insert(total) != total
        || n > total.saturating_sub(offset)
        || (n == 0 && offset != total)
    {
        return Err(Error::Protocol);
    }
    Ok(offset + n == total)
}
async fn reconcile(
    db: &Database,
    session: &Session,
    request: &Request,
    rx: watch::Receiver<Request>,
    available: &watch::Sender<Vec<(String, String)>>,
) -> Result<()> {
    let views = session.libraries().await?;
    current(&rx)?;
    available.send_replace(
        views
            .iter()
            .map(|v| (v.id.clone(), v.name.clone()))
            .collect(),
    );
    let mut libraries = Vec::new();
    db.call(|db| Catalog::new(db).begin()).await?;
    for library in views {
        if request
            .enabled
            .as_ref()
            .is_some_and(|ids| !ids.contains(&library.id))
        {
            continue;
        }
        let (mut offset, mut expected) = (0, None);
        loop {
            current(&rx)?;
            let page = session.tracks(&library.id, offset, 200).await?;
            let n = page.items.len();
            let done = check_page(offset, n, page.total_record_count, &mut expected)?;
            let id = library.id.clone();
            db.call(move |db| Catalog::new(db).stage(&id, &page.items))
                .await?;
            if done {
                break;
            }
            offset += n;
        }
        libraries.push((library.id, library.name));
    }
    if !libraries.is_empty() {
        let (mut index, mut expected) = (0, None);
        loop {
            current(&rx)?;
            let (lists, count) = session.playlists(index).await?;
            let last = check_page(index, lists.len(), count, &mut expected)?;
            index += lists.len();
            for p in lists {
                let (mut offset, mut size) = (0, None);
                loop {
                    current(&rx)?;
                    let page = session.entries(&p, offset).await?;
                    if page.start_index != offset {
                        return Err(Error::Protocol);
                    }
                    let n = page.items.len();
                    let done = check_page(offset, n, page.total_record_count, &mut size)?;
                    let id = p.id().to_owned();
                    let title = p.title.clone();
                    db.call(move |db| {
                        Catalog::new(db).stage_playlist(&id, &title, offset, &page.items)
                    })
                    .await?;
                    if done {
                        break;
                    }
                    offset += n;
                }
            }
            if last {
                break;
            }
        }
    }
    current(&rx)?;
    db.call(move |db| Catalog::new(db).publish(&libraries, || current(&rx).is_ok()))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_pages_are_not_a_deletion_signal() {
        let mut expected = None;
        assert_eq!(check_page(0, 200, 215, &mut expected), Ok(false));
        assert_eq!(check_page(200, 0, 215, &mut expected), Err(Error::Protocol));
        assert_eq!(check_page(200, 1, 201, &mut expected), Err(Error::Protocol));
        assert_eq!(check_page(200, 15, 215, &mut expected), Ok(true));
        assert_eq!(check_page(0, 0, 0, &mut None), Ok(true));
    }
}
