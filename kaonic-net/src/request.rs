use crate::{error::NetworkError, network_time_elapsed, packet::PacketId, NetworkTime};
use core::marker::PhantomData;

/// Delivers a response of type `T` to whoever made the request.
pub trait Responder<T> {
    /// Delivers `response` to the request `id`.
    fn respond(self, id: PacketId, response: T);
}

/// A pending request that expires after its timeout; `R` delivers its response of type `T`.
pub struct Request<T, R: Responder<T>> {
    id: PacketId,
    start_time: NetworkTime,
    timeout: core::time::Duration,
    responder: R,
    _response_type: PhantomData<T>,
}

impl<T, R: Responder<T>> Request<T, R> {
    /// A request `id` made at `current_time`.
    pub fn new(
        id: PacketId,
        current_time: NetworkTime,
        timeout: core::time::Duration,
        responder: R,
    ) -> Self {
        Self {
            id,
            start_time: current_time,
            timeout,
            responder,
            _response_type: PhantomData::default(),
        }
    }
}

/// Up to `Q` pending requests, matched to responses by id.
pub struct RequestQueue<const Q: usize, T, R>
where
    R: Responder<T>,
{
    queue: [Option<Request<T, R>>; Q],
}

impl<const Q: usize, T, R: Responder<T>> RequestQueue<Q, T, R> {
    /// An empty queue.
    pub fn new() -> Self {
        Self {
            queue: core::array::from_fn(|_| None),
        }
    }

    /// Delivers `item` to request `id` and removes it; ignored if no such request is pending.
    pub fn response(&mut self, id: PacketId, item: T) {
        let request = self
            .queue
            .iter_mut()
            .find(|slot| slot.as_ref().is_some_and(|item| item.id == id))
            .and_then(|slot| slot.take());

        if let Some(request) = request {
            request.responder.respond(id, item);
        }
    }

    /// Removes request `id` and returns its responder.
    pub fn take(&mut self, id: PacketId) -> Option<R> {
        self.queue
            .iter_mut()
            .find_map(|slot| slot.take_if(|request| request.id == id))
            .map(|request| request.responder)
    }

    /// Removes request `id`.
    pub fn cancel(&mut self, id: PacketId) {
        let _ = self.take(id);
    }

    /// Registers request `id`, first dropping expired ones.
    ///
    /// [`NetworkError::Busy`] if all `Q` slots are taken.
    pub fn request(
        &mut self,
        id: PacketId,
        current_time: NetworkTime,
        timeout: core::time::Duration,
        responder: R,
    ) -> Result<(), NetworkError> {
        self.queue.iter_mut().for_each(|slot| {
            if slot
                .as_ref()
                .is_some_and(|req| network_time_elapsed(req.start_time, current_time, req.timeout))
            {
                *slot = None;
            }
        });

        if let Some(slot) = self.queue.iter_mut().find(|x| x.is_none()) {
            *slot = Some(Request::new(id, current_time, timeout, responder));
            Ok(())
        } else {
            Err(NetworkError::Busy)
        }
    }
}
