//! Writing a planet down and reading it back with one description of what it consists of, so the
//! two can never disagree.

use std::io::{self, Read, Write};

use bytemuck::Pod;

pub enum Tape<'a> {
    Write(&'a mut dyn Write),
    Read(&'a mut dyn Read),
}

impl Tape<'_> {
    pub fn reading(&self) -> bool {
        matches!(self, Self::Read(_))
    }

    pub fn one<T: Pod>(&mut self, value: &mut T) -> io::Result<()> {
        self.some(std::slice::from_mut(value))
    }

    /// As many values as there already is room for.
    pub fn some<T: Pod>(&mut self, values: &mut [T]) -> io::Result<()> {
        let bytes: &mut [u8] = bytemuck::cast_slice_mut(values);
        match self {
            Self::Write(out) => out.write_all(bytes),
            Self::Read(input) => input.read_exact(bytes),
        }
    }

    /// The length of a list. Refuses what no planet would hold.
    pub fn count(&mut self, count: usize) -> io::Result<usize> {
        let mut count = count as u32;
        self.one(&mut count)?;
        if count > 1 << 23 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a planet"));
        }
        Ok(count as usize)
    }

    pub fn list<T: Pod>(&mut self, values: &mut Vec<T>) -> io::Result<()> {
        let count = self.count(values.len())?;
        values.resize(count, T::zeroed());
        self.some(values)
    }
}
