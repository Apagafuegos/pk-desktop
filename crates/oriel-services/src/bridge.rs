//! Connects the interface to the services.
//!
//! The interface owns the main thread and may never wait. The services run on threads of their
//! own. A [`Request`] goes one way and its answer comes back as a future that any executor can
//! poll. Dropping that future drops the answer, but never stops work that has begun.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::runtime::{Builder, Runtime};
use tokio::sync::{broadcast, oneshot};

use crate::ServiceError;

/// Events that a slow receiver may lag behind before it misses some.
const EVENT_BUFFER: usize = 64;

/// Something the interface asks of the service `S`.
pub trait Request<S>: Send + 'static {
    type Reply: Send + 'static;

    fn run(self, service: Arc<S>)
    -> impl Future<Output = Result<Self::Reply, ServiceError>> + Send;
}

/// Sends out events. Belongs to the service.
#[derive(Clone)]
pub struct Events<E>(broadcast::Sender<E>);

impl<E: Clone> Events<E> {
    /// Tells everybody who listens. It is fine if nobody does.
    pub fn emit(&self, event: E) {
        let _ = self.0.send(event);
    }

    /// For the service itself.
    pub fn stream(&self) -> EventStream<E> {
        EventStream(self.0.subscribe())
    }
}

/// Owns the threads. Dropping it stops them.
pub struct ServiceRuntime<S, E> {
    runtime: Option<Runtime>,
    handle: ServiceHandle<S, E>,
}

impl<S: Send + Sync + 'static, E: Clone + Send + 'static> ServiceRuntime<S, E> {
    /// Starts the threads, then builds the service on them.
    pub fn start(
        build: impl FnOnce(Events<E>) -> Result<S, ServiceError>,
    ) -> Result<Self, ServiceError> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("oriel-service")
            .enable_all()
            .build()
            .map_err(|_| ServiceError::Storage)?;
        let (sender, _) = broadcast::channel(EVENT_BUFFER);
        let events = Events(sender.clone());
        let service = {
            let _guard = runtime.enter();
            Arc::new(build(events)?)
        };
        let handle = ServiceHandle {
            service,
            runtime: runtime.handle().clone(),
            events: sender,
        };
        Ok(Self {
            runtime: Some(runtime),
            handle,
        })
    }

    #[must_use]
    pub fn handle(&self) -> ServiceHandle<S, E> {
        self.handle.clone()
    }
}

impl<S, E> Drop for ServiceRuntime<S, E> {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// What the interface holds. Cheap to clone.
pub struct ServiceHandle<S, E> {
    service: Arc<S>,
    runtime: tokio::runtime::Handle,
    events: broadcast::Sender<E>,
}

impl<S, E> Clone for ServiceHandle<S, E> {
    fn clone(&self) -> Self {
        Self {
            service: self.service.clone(),
            runtime: self.runtime.clone(),
            events: self.events.clone(),
        }
    }
}

impl<S: Send + Sync + 'static, E: Clone + Send + 'static> ServiceHandle<S, E> {
    /// Starts the request at once. The future only waits for the answer.
    pub fn call<Q: Request<S>>(
        &self,
        request: Q,
    ) -> impl Future<Output = Result<Q::Reply, ServiceError>> + Send + 'static {
        let (sender, receiver) = oneshot::channel();
        let service = self.service.clone();
        self.runtime.spawn(async move {
            let _ = sender.send(request.run(service).await);
        });
        async move { receiver.await.unwrap_or(Err(ServiceError::Stopped)) }
    }

    /// Like [`Self::call`], but gives `None` if `latest` has seen a newer request meanwhile.
    pub fn call_latest<Q: Request<S>>(
        &self,
        latest: &Latest,
        request: Q,
    ) -> impl Future<Output = Option<Result<Q::Reply, ServiceError>>> + Send + 'static {
        let ticket = latest.next();
        let answer = self.call(request);
        async move {
            let answer = answer.await;
            ticket.is_current().then_some(answer)
        }
    }

    /// Waits for the answer on this thread. Only for the end of the application.
    pub fn call_blocking<Q: Request<S>>(&self, request: Q) -> Result<Q::Reply, ServiceError> {
        self.runtime.block_on(request.run(self.service.clone()))
    }

    /// Tells everybody who listens. For what happens outside of the services.
    pub fn emit(&self, event: E) {
        let _ = self.events.send(event);
    }

    #[must_use]
    pub fn events(&self) -> EventStream<E> {
        EventStream(self.events.subscribe())
    }
}

/// Every event from the moment on when it was made.
pub struct EventStream<E>(broadcast::Receiver<E>);

impl<E: Clone> EventStream<E> {
    /// `None` once the application is closing. Skips what a slow receiver has missed.
    pub async fn next(&mut self) -> Option<E> {
        loop {
            match self.0.recv().await {
                Ok(event) => return Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// Numbers the requests of one place, such as the search field, so that only the answer to the
/// last one counts.
#[derive(Clone, Default)]
pub struct Latest(Arc<AtomicU64>);

impl Latest {
    /// Makes every earlier ticket worthless.
    #[must_use]
    pub fn next(&self) -> Ticket {
        let number = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        Ticket {
            latest: self.0.clone(),
            number,
        }
    }
}

pub struct Ticket {
    latest: Arc<AtomicU64>,
    number: u64,
}

impl Ticket {
    #[must_use]
    pub fn is_current(&self) -> bool {
        self.latest.load(Ordering::SeqCst) == self.number
    }
}
