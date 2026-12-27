//! The requests under way. When there are too many the oldest ends for the new one: clients that
//! take forever keep no one else out.

use std::{
    collections::BTreeMap,
    net::{Shutdown, TcpStream},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub(crate) struct Open {
    most: usize,
    streams: Mutex<BTreeMap<u64, Arc<TcpStream>>>,
}

impl Open {
    pub(crate) const fn new(most: usize) -> Open {
        Open {
            most,
            streams: Mutex::new(BTreeMap::new()),
        }
    }

    fn streams(&self) -> MutexGuard<'_, BTreeMap<u64, Arc<TcpStream>>> {
        self.streams.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes one more, and returns the key it ends by.
    pub(crate) fn begin(&self, stream: &Arc<TcpStream>) -> u64 {
        let mut streams = self.streams();
        if streams.len() >= self.most
            && let Some((_, oldest)) = streams.pop_first()
        {
            // What answers it fails at its next read or write.
            let _ = oldest.shutdown(Shutdown::Both);
        }
        let key = streams.last_key_value().map_or(0, |(key, _)| key + 1);
        streams.insert(key, stream.clone());
        key
    }

    pub(crate) fn end(&self, key: u64) {
        self.streams().remove(&key);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.streams().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Read, net::TcpListener};

    #[test]
    fn the_oldest_ends_for_a_new_one_when_there_are_too_many() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let open = Open::new(2);
        let mut clients = Vec::new();
        let mut keys = Vec::new();
        for _ in 0..3 {
            clients.push(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
            keys.push(open.begin(&Arc::new(listener.accept().unwrap().0)));
        }
        // Only the first was closed: reading the others waits.
        assert_eq!(clients[0].read(&mut [0]).unwrap(), 0);
        for client in &mut clients[1..] {
            client.set_nonblocking(true).unwrap();
            let waits = client.read(&mut [0]).unwrap_err();
            assert_eq!(waits.kind(), std::io::ErrorKind::WouldBlock);
        }
        // Its own end, which comes later, takes no other's place.
        open.end(keys[0]);
        assert!(!open.is_empty());
        open.end(keys[1]);
        open.end(keys[2]);
        assert!(open.is_empty());
    }
}
