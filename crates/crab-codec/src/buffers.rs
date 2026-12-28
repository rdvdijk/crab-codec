use std::sync::{Arc, Mutex};

/// The most samples in buffers that wait to be used again. They take 128 MiB.
const MAX_FREE_SAMPLES: usize = 1 << 25;

/// Sample buffers that are used again for later frames.
///
/// Frames are filled on one thread and released on another. Memory allocators often keep such
/// memory instead of using it again, which can double the memory that the program takes.
#[derive(Clone, Default)]
pub struct Buffers(Arc<Mutex<Vec<Vec<i32>>>>);

impl Buffers {
    /// An empty buffer with room for this many samples.
    pub fn take(&self, samples: usize) -> Vec<i32> {
        let free = self.0.lock().unwrap().pop();
        // In a file made for this purpose, small frames could otherwise occupy many large buffers.
        let fits =
            |buffer: &Vec<i32>| (samples..=samples + samples / 4).contains(&buffer.capacity());
        free.filter(fits)
            .unwrap_or_else(|| Vec::with_capacity(samples))
    }

    pub fn give_back(&self, buffers: impl IntoIterator<Item = Vec<i32>>) {
        let mut free = self.0.lock().unwrap();
        let mut total: usize = free.iter().map(Vec::capacity).sum();
        for mut buffer in buffers {
            total += buffer.capacity();
            if total > MAX_FREE_SAMPLES {
                break;
            }
            buffer.clear();
            free.push(buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_buffers_of_a_suitable_size_are_used_again() {
        let buffers = Buffers::default();
        let give = |samples| {
            let buffer = Vec::with_capacity(samples);
            let address = buffer.as_ptr();
            buffers.give_back([buffer]);
            address
        };
        let address = give(1000);
        let buffer = buffers.take(900);
        assert!(buffer.as_ptr() == address && buffer.is_empty());
        for unsuitable in [100, 2000] {
            give(1000);
            assert!((unsuitable..1000 + unsuitable).contains(&buffers.take(unsuitable).capacity()));
            assert!(buffers.0.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn few_large_buffers_are_kept() {
        let buffers = Buffers::default();
        buffers.give_back((0..5).map(|_| Vec::with_capacity(MAX_FREE_SAMPLES / 3)));
        assert_eq!(buffers.0.lock().unwrap().len(), 3);
    }
}
