//! serde for what it has no way of its own for: arrays past 32 elements and
//! arrays of those, and maps keyed by more than a number or a name.

/// fixed arrays of any length, nested or boxed, as one list of words.
pub mod big {
    use serde::de::{Deserialize, Deserializer, Error};
    use serde::ser::{Serialize, Serializer};

    pub trait Words: Sized {
        fn put(&self, out: &mut Vec<u32>);
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self>;
    }

    macro_rules! word {
        ($($kind:ty),*) => {$(
            impl Words for $kind {
                fn put(&self, out: &mut Vec<u32>) {
                    out.push(*self as u32);
                }
                fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
                    words.next().map(|&word| word as $kind)
                }
            }
        )*};
    }
    word!(u8, u16, u32, i8, i16, i32);

    impl Words for bool {
        fn put(&self, out: &mut Vec<u32>) {
            out.push(*self as u32);
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            words.next().map(|&word| word != 0)
        }
    }

    impl Words for f32 {
        fn put(&self, out: &mut Vec<u32>) {
            out.push(self.to_bits());
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            words.next().map(|&word| f32::from_bits(word))
        }
    }

    impl Words for u64 {
        fn put(&self, out: &mut Vec<u32>) {
            out.extend([*self as u32, (*self >> 32) as u32]);
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            Some(*words.next()? as u64 | (*words.next()? as u64) << 32)
        }
    }

    impl<T: Words, const N: usize> Words for [T; N] {
        fn put(&self, out: &mut Vec<u32>) {
            self.iter().for_each(|item| item.put(out));
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            let items: Vec<T> = (0..N).map(|_| T::take(words)).collect::<Option<_>>()?;
            items.try_into().ok()
        }
    }

    impl<T: Words> Words for Box<T> {
        fn put(&self, out: &mut Vec<u32>) {
            (**self).put(out);
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            T::take(words).map(Box::new)
        }
    }

    impl<T: Words> Words for Vec<T> {
        fn put(&self, out: &mut Vec<u32>) {
            out.push(self.len() as u32);
            self.iter().for_each(|item| item.put(out));
        }
        fn take(words: &mut std::slice::Iter<u32>) -> Option<Self> {
            let len = *words.next()? as usize;
            (0..len).map(|_| T::take(words)).collect()
        }
    }

    pub fn serialize<T: Words, S: Serializer>(value: &T, serializer: S) -> Result<S::Ok, S::Error> {
        let mut words = Vec::new();
        value.put(&mut words);
        words.serialize(serializer)
    }

    pub fn deserialize<'de, T: Words, D: Deserializer<'de>>(deserializer: D) -> Result<T, D::Error> {
        let words = Vec::<u32>::deserialize(deserializer)?;
        let mut left = words.iter();
        let value = T::take(&mut left).ok_or_else(|| D::Error::custom("too few words"))?;
        match left.next() {
            Some(_) => Err(D::Error::custom("too many words")),
            None => Ok(value),
        }
    }
}

/// a map as a list of key and value pairs, for keys JSON can't have.
pub mod pairs {
    use serde::de::{Deserialize, Deserializer};
    use serde::ser::{Serialize, Serializer};

    pub fn serialize<M, K, V, S>(map: &M, serializer: S) -> Result<S::Ok, S::Error>
    where
        for<'a> &'a M: IntoIterator<Item = (&'a K, &'a V)>,
        K: Serialize,
        V: Serialize,
        S: Serializer,
    {
        serializer.collect_seq(map)
    }

    pub fn deserialize<'de, M, K, V, D>(deserializer: D) -> Result<M, D::Error>
    where
        M: FromIterator<(K, V)>,
        K: Deserialize<'de>,
        V: Deserialize<'de>,
        D: Deserializer<'de>,
    {
        Vec::<(K, V)>::deserialize(deserializer).map(|pairs| pairs.into_iter().collect())
    }
}

/// bitflags as their bits.
pub mod flags {
    use bitflags::Flags;
    use serde::de::{Deserialize, Deserializer};
    use serde::ser::{Serialize, Serializer};

    pub fn serialize<F: Flags, S: Serializer>(flags: &F, serializer: S) -> Result<S::Ok, S::Error>
    where
        F::Bits: Serialize,
    {
        flags.bits().serialize(serializer)
    }

    pub fn deserialize<'de, F: Flags, D: Deserializer<'de>>(deserializer: D) -> Result<F, D::Error>
    where
        F::Bits: Deserialize<'de>,
    {
        F::Bits::deserialize(deserializer).map(F::from_bits_retain)
    }
}
