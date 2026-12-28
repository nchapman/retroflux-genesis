//! GX vdp_ctrl.c DMA scheduler. See the license in mode5.rs.
use super::{LINE, Vdp};
use std::ops::Range;

/// The most words that a transfer moves in a line, at the highest rate.
const LINE_WORDS: u32 = 204;

impl Vdp {
    fn length(&self) -> u32 {
        let n = u16::from_le_bytes([self.reg[19], self.reg[20]]);
        if n == 0 { 65536 } else { n.into() }
    }
    pub(super) fn begin_dma(&mut self) {
        self.dma_bank = self.reg[23];
        self.dma_source = u16::from_le_bytes([self.reg[21], self.reg[22]]);
        self.supplied = 0;
        self.consumed = 0;
        self.fill_pending = self.dma_bank >> 6 == 2;
        self.dma_left = if self.fill_pending { 0 } else { self.length() };
        if self.fill_pending {
            // Busy while waiting for data, but GX forgets it at the next frame.
            self.dma_end = self.now + self.timing.frame();
        } else if self.dma_bank >> 6 == 3 {
            self.dma_batch(0);
        }
    }
    pub(super) fn start_fill(&mut self) {
        self.fill_pending = false;
        self.dma_left = self.length();
        let delay = self.stalls + 2 * (LINE / self.rate(self.blank()));
        self.dma_batch(delay);
    }
    // The machine supplies the bus words synchronously, but the VDP can
    // consume them over several scanlines. A17..A23 do not carry from A16.
    #[inline]
    pub(crate) fn dma_address(&self) -> Option<u32> {
        if self.dma_bank & 128 != 0 || self.supplied >= self.dma_left + self.consumed {
            return None;
        }
        let word = self.dma_source.wrapping_add(self.supplied as u16);
        Some(((self.dma_bank as u32) << 17) | ((word as u32) << 1))
    }
    /// Port of GX's SVP and Sega CD cases: data from there arrives one access late, so the
    /// first write is stale bus data and the last word is never written.
    pub(crate) fn delay_dma_source(&mut self, slow: Range<u32>) {
        if self.supplied == 0 && self.dma_address().is_some_and(|a| slow.contains(&a)) {
            self.increment();
            self.dma_left -= 1;
        }
    }
    /// Read again the words that the batch at `end` can write, for a source
    /// that can change while the 68000 is held. The line after refreshes its
    /// own words. A word that can no longer be read keeps its last value; GX
    /// reads open bus. Only a Sega CD whose own CPU changes the word RAM mode
    /// during a transfer can tell.
    pub(crate) fn refresh_dma(&mut self, end: u64, read: impl Fn(u32) -> Option<u16>) {
        if self.dma_bank & 128 != 0 || self.dma_left == 0 {
            return;
        }
        // One batch covers the whole of the blanking lines.
        let rows = self.rows.min(self.next_height());
        let blank = self.timing.phase(end) < u64::from(self.last_line() - rows) * LINE;
        let last = if blank {
            self.supplied
        } else {
            self.supplied.min(self.consumed + LINE_WORDS)
        };
        for i in self.consumed..last {
            let word = self.dma_source.wrapping_add(i as u16);
            let addr = (u32::from(self.dma_bank) << 17) | (u32::from(word) << 1);
            if let Some(value) = read(addr) {
                self.dma_input.0[i as usize] = value;
            }
        }
    }
    #[cfg(test)]
    pub(super) fn dma_word(&mut self, value: u16) {
        self.external_word(self.now, value);
    }
    /// Hold the word at `dma_address`. Returns whether it is the last.
    #[inline]
    pub(super) fn queue_word(&mut self, value: u16) -> bool {
        count!(external);
        if self.dma_address().is_none() {
            return false;
        }
        self.dma_input.0[self.supplied as usize] = value;
        self.supplied += 1;
        self.supplied == self.dma_left
    }
    pub(super) fn supplied_all(&mut self, delay: u64) {
        self.stalls += self.bus_time(delay);
        self.dma_batch(delay);
    }
    fn rate(&self, blank: bool) -> u64 {
        let external = self.dma_bank & 128 == 0;
        let word = external && self.code & 6 != 0;
        let rate = match (blank || !self.enabled(), self.wide(), word) {
            (false, false, _) => 16,
            (false, true, _) => 18,
            (true, false, true) => 161,
            (true, true, true) => 198,
            (true, false, false) => 166,
            (true, true, false) => 204,
        };
        if (external && !word) || self.dma_bank >> 6 == 3 {
            rate / 2
        } else {
            rate
        }
    }
    // GX batches all blanking lines except the last; active lines have
    // separate integer budgets. Do not carry fractional slots between them.
    fn budget(&self, at: u64, rows: u16, remaining: u32, delay: u64) -> (u32, u64) {
        let blank_end = u64::from(self.last_line() - rows) * LINE;
        let phase = self.timing.phase(at);
        let blank = phase < blank_end;
        let rate = self.rate(blank);
        let duration = if blank {
            blank_end - phase
        } else {
            LINE - at % LINE
        };
        // GX multiplies the signed cycle budget by an unsigned rate. If
        // a fill seed or refreshed dispatch runs past the line, that wraps to more slots than
        // any transfer can use: commit the whole batch, but keep it busy.
        let slots = duration.saturating_sub(delay) * rate / LINE;
        if delay > duration || u64::from(remaining) < slots {
            (remaining, delay + u64::from(remaining) * LINE / rate)
        } else {
            (slots as u32, duration)
        }
    }
    fn bus_time(&self, delay: u64) -> u64 {
        let mut at = self.now;
        let mut left = self.dma_left;
        let mut rows = self.rows;
        while left != 0 {
            let (count, ticks) =
                self.budget(at, rows, left, if at == self.now { delay } else { 0 });
            at += ticks;
            left -= count;
            if self.timing.phase(at) == 0 {
                rows = self.next_height();
            }
        }
        at - self.now - delay
    }
    pub(super) fn dma_batch(&mut self, delay: u64) {
        let external = self.dma_bank & 128 == 0;
        if self.dma_left == 0 || (external && self.supplied - self.consumed < self.dma_left) {
            return;
        }
        let (count, ticks) = self.budget(self.now, self.rows, self.dma_left, delay);
        if external {
            let redraw = self.can_redraw(ticks);
            for _ in 0..count {
                let word = &mut self.dma_input.0[self.consumed as usize];
                let word = std::mem::take(word);
                self.bus_write(word, redraw);
                self.consumed += 1;
            }
        } else {
            self.dma_end = self.now + ticks;
            for _ in 0..count {
                self.internal_transfer();
            }
        }
        self.dma_left -= count;
        if self.dma_left == 0 {
            let source = u16::from_le_bytes([self.reg[21], self.reg[22]]);
            let end = source.wrapping_add(self.length() as u16);
            [self.reg[21], self.reg[22]] = end.to_le_bytes();
            self.reg[19] = 0;
            self.reg[20] = 0;
            self.consumed = 0;
            self.supplied = 0;
            if std::mem::take(&mut self.held) {
                let level = self.write_control(self.held_control);
                if level != 0 {
                    self.request(level);
                }
            }
        }
    }
    fn internal_transfer(&mut self) {
        count!(internal);
        let i = (self.addr as usize >> 1) & 63;
        if self.dma_bank >> 6 == 3 {
            if self.code & 16 == 0 {
                return;
            }
            self.write_adjacent(self.byte(self.dma_source as usize ^ 1));
            self.dma_source = self.dma_source.wrapping_add(1);
        } else {
            let next = self.fifo[self.slot as usize];
            match self.code & 15 {
                1 => self.write_adjacent((self.fifo[(self.slot as usize + 3) & 3] >> 8) as u8),
                3 => self.cram[i] = next & 0xeee,
                5 => self.vsram[i] = next,
                _ => {}
            }
        }
        self.increment();
    }
    fn write_adjacent(&mut self, value: u8) {
        let i = self.addr as usize >> 1;
        let lane = (self.addr as usize & 1) ^ 1;
        let update = |word: &mut u16| {
            let mut bytes = word.to_be_bytes();
            bytes[lane] = value;
            *word = u16::from_be_bytes(bytes);
        };
        let mut word = self.vram.words()[i];
        update(&mut word);
        self.vram.write(i, word);
        if let Some(offset) = self.sat_index(i) {
            update(&mut self.sat[offset]);
            self.sprite_list.valid = false;
        }
    }
}
