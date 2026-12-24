//! geometry interpolation: once a top picture is done its GPU work runs again, each draw's changed float uniforms
//! halfway to the same draw's in the picture before, and the panel shows that picture between the two.

use crate::shader::{Vec4, FLOAT_UNIFORMS};
use std::collections::HashMap;

/// the GPU work of a picture, to run again
pub(crate) enum Op {
    List(u32, u32, Vec<u32>),
    Fill(u32, u32, u32, u32),
    Copy(u32, u32, u32, u32, u32),
    Transfer(u32, u32, u32, u32, u32),
}

#[derive(Default)]
pub(crate) struct Mid {
    pub ops: Vec<Op>,
    pub start: Option<Box<Book>>,
    /// each draw's key and float uniforms, of the picture before and of this one
    pub last: Vec<(u64, [Vec4; FLOAT_UNIFORMS])>,
    pub now: Vec<(u64, [Vec4; FLOAT_UNIFORMS])>,
    earlier: HashMap<u64, Vec<usize>>,
    pub replaying: bool,
    blending: bool,
    pub words: Option<Vec<u32>>,
    /// presents since one asked for interpolation, and since the last top picture
    pub idle: u32,
    pub presents: u32,
}

impl Mid {
    /// before a draw: its uniforms kept, or while blending, them halfway to the same draw's before
    pub fn uniforms(&mut self, key: u64, uniforms: &[Vec4; FLOAT_UNIFORMS]) -> Option<Box<[Vec4; FLOAT_UNIFORMS]>> {
        if !self.replaying {
            self.now.push((key, *uniforms));
            return None;
        }
        if !self.blending {
            return None;
        }
        let at = self.earlier.get_mut(&key).and_then(Vec::pop)?;
        let before = &self.last[at].1;
        if before == uniforms {
            return None;
        }
        let mut blended = Box::new(*uniforms);
        for (out, old) in blended.iter_mut().zip(before) {
            if out != old {
                for (o, b) in out.iter_mut().zip(old) {
                    *o = (*o + *b) * 0.5;
                }
            }
        }
        Some(blended)
    }

    /// whether this picture's draws are enough the last one's to draw one halfway, and ready to if so
    pub fn worth(&mut self) -> bool {
        let mut earlier: HashMap<u64, Vec<usize>> = HashMap::new();
        for (at, (key, _)) in self.last.iter().enumerate().rev() {
            earlier.entry(*key).or_default().push(at);
        }
        let mut left = earlier.clone();
        let matched = self.now.iter().filter(|(key, _)| left.get_mut(key).and_then(Vec::pop).is_some()).count();
        self.earlier = earlier;
        // a title drawing a picture each present has none between to show
        let slow = std::mem::take(&mut self.presents) >= 2;
        slow && self.start.is_some() && !self.now.is_empty() && matched * 2 >= self.now.len()
    }

    pub fn blend(&mut self, on: bool) {
        (self.replaying, self.blending) = (true, on);
    }

    /// this picture is the one before the next
    pub fn next(&mut self) {
        std::mem::swap(&mut self.last, &mut self.now);
        self.now.clear();
        (self.start, self.replaying, self.blending) = (None, false, false);
        self.ops.clear();
    }
}

/// the GPU's state the work of a picture changes, kept to put back after it runs again
pub(crate) struct Book {
    internal: Box<[u32]>,
    vertex_shader: crate::shader::ShaderUnit,
    geometry_shader: crate::shader::ShaderUnit,
    fixed_attributes: [crate::shader::Vec4; 16],
    fixed_attribute_staging: [u32; 3],
    fixed_attribute_words: usize,
    immediate: crate::Immediate,
    pending_jump: Option<(u32, u32)>,
    framebuffers: [crate::FramebufferConfig; 2],
    screen_buffers: Vec<(usize, u32, u32)>,
    stale: [Vec<u32>; 2],
    fresh: [Option<u32>; 2],
    spoiled: [bool; 2],
    top_pictures: u64,
    list_stats: Option<Box<crate::ListStats>>,
    command_lists: u64,
    draw_calls: u64,
    fills: u64,
    transfers: u64,
    pictures: u64,
    sent: Vec<(u32, u64)>,
    presented: Option<[(u32, u64); 2]>,
    presented_frame: u64,
    presented_new: f64,
    shown: u64,
    vertices_drawn: u64,
    skip_draws: bool,
    most_skipped: u32,
    pictures_skipped: [u32; 3],
    keep_bottom: bool,
    top_sent: bool,
    top_sent_before: [bool; 2],
    top_shown: u32,
    skipping: bool,
    drawing: bool,
    picture_hash: u64,
    bottom_hashes: [u64; 2],
    bottom_first: u64,
    bottom_skipped: u32,
    screens_drawn: u8,
    skipping_frame: bool,
    skipped_targets: Vec<(u32, u32)>,
    both_screens: bool,
    bottom_held: bool,
    misfired_at: u64,
    misfires: u8,
    bottom_redraws: u8,
    bottom_full_rate: bool,
    skip_bottom: bool,
    skip_right_eye: bool,
    right_buffers: Vec<u32>,
    shown_buffers: Vec<u32>,
    twins: crate::Twins,
    stereo: bool,
    left_eye: Option<u32>,
    right_eye_candidate: bool,
    right_eye_seen: u32,
    right_eye_wait: u32,
    right_eye_short: u8,
    right_eye_missed: u8,
    period_target: u32,
    skipped_bottom: bool,
    bottom_from: Option<(u32, u32)>,
    right_eye_wrong: bool,
    skipped_at: u64,
    bottom_shown: Option<u32>,
    bottom_pictures: u64,
}

impl crate::Gpu {
    pub(crate) fn book(&self) -> Book {
        Book {
            internal: self.internal.clone(),
            vertex_shader: self.vertex_shader.clone(),
            geometry_shader: self.geometry_shader.clone(),
            fixed_attributes: self.fixed_attributes.clone(),
            fixed_attribute_staging: self.fixed_attribute_staging.clone(),
            fixed_attribute_words: self.fixed_attribute_words.clone(),
            immediate: self.immediate.clone(),
            pending_jump: self.pending_jump.clone(),
            framebuffers: self.framebuffers.clone(),
            screen_buffers: self.screen_buffers.clone(),
            stale: self.stale.clone(),
            fresh: self.fresh.clone(),
            spoiled: self.spoiled,
            top_pictures: self.top_pictures.clone(),
            list_stats: self.list_stats.clone(),
            command_lists: self.command_lists.clone(),
            draw_calls: self.draw_calls.clone(),
            fills: self.fills.clone(),
            transfers: self.transfers.clone(),
            pictures: self.pictures.clone(),
            sent: self.sent.clone(),
            presented: self.presented.clone(),
            presented_frame: self.presented_frame.clone(),
            presented_new: self.presented_new.clone(),
            shown: self.shown.clone(),
            vertices_drawn: self.vertices_drawn.clone(),
            skip_draws: self.skip_draws.clone(),
            most_skipped: self.most_skipped.clone(),
            pictures_skipped: self.pictures_skipped.clone(),
            keep_bottom: self.keep_bottom.clone(),
            top_sent: self.top_sent.clone(),
            top_sent_before: self.top_sent_before.clone(),
            top_shown: self.top_shown.clone(),
            skipping: self.skipping.clone(),
            drawing: self.drawing.clone(),
            picture_hash: self.picture_hash.clone(),
            bottom_hashes: self.bottom_hashes.clone(),
            bottom_first: self.bottom_first.clone(),
            bottom_skipped: self.bottom_skipped.clone(),
            screens_drawn: self.screens_drawn.clone(),
            skipping_frame: self.skipping_frame.clone(),
            skipped_targets: self.skipped_targets.clone(),
            both_screens: self.both_screens.clone(),
            bottom_held: self.bottom_held.clone(),
            misfired_at: self.misfired_at.clone(),
            misfires: self.misfires.clone(),
            bottom_redraws: self.bottom_redraws.clone(),
            bottom_full_rate: self.bottom_full_rate.clone(),
            skip_bottom: self.skip_bottom.clone(),
            skip_right_eye: self.skip_right_eye.clone(),
            right_buffers: self.right_buffers.clone(),
            shown_buffers: self.shown_buffers.clone(),
            twins: self.twins.clone(),
            stereo: self.stereo.clone(),
            left_eye: self.left_eye.clone(),
            right_eye_candidate: self.right_eye_candidate.clone(),
            right_eye_seen: self.right_eye_seen.clone(),
            right_eye_wait: self.right_eye_wait.clone(),
            right_eye_short: self.right_eye_short.clone(),
            right_eye_missed: self.right_eye_missed.clone(),
            period_target: self.period_target.clone(),
            skipped_bottom: self.skipped_bottom.clone(),
            bottom_from: self.bottom_from.clone(),
            right_eye_wrong: self.right_eye_wrong.clone(),
            skipped_at: self.skipped_at.clone(),
            bottom_shown: self.bottom_shown.clone(),
            bottom_pictures: self.bottom_pictures.clone(),
        }
    }

    pub(crate) fn rebook(&mut self, book: &Book) {
        self.internal.clone_from(&book.internal);
        self.vertex_shader.clone_from(&book.vertex_shader);
        self.geometry_shader.clone_from(&book.geometry_shader);
        self.fixed_attributes.clone_from(&book.fixed_attributes);
        self.fixed_attribute_staging.clone_from(&book.fixed_attribute_staging);
        self.fixed_attribute_words.clone_from(&book.fixed_attribute_words);
        self.immediate.clone_from(&book.immediate);
        self.pending_jump.clone_from(&book.pending_jump);
        self.framebuffers.clone_from(&book.framebuffers);
        self.screen_buffers.clone_from(&book.screen_buffers);
        self.stale.clone_from(&book.stale);
        self.fresh.clone_from(&book.fresh);
        self.spoiled = book.spoiled;
        self.top_pictures.clone_from(&book.top_pictures);
        self.list_stats.clone_from(&book.list_stats);
        self.command_lists.clone_from(&book.command_lists);
        self.draw_calls.clone_from(&book.draw_calls);
        self.fills.clone_from(&book.fills);
        self.transfers.clone_from(&book.transfers);
        self.pictures.clone_from(&book.pictures);
        self.sent.clone_from(&book.sent);
        self.presented.clone_from(&book.presented);
        self.presented_frame.clone_from(&book.presented_frame);
        self.presented_new.clone_from(&book.presented_new);
        self.shown.clone_from(&book.shown);
        self.vertices_drawn.clone_from(&book.vertices_drawn);
        self.skip_draws.clone_from(&book.skip_draws);
        self.most_skipped.clone_from(&book.most_skipped);
        self.pictures_skipped.clone_from(&book.pictures_skipped);
        self.keep_bottom.clone_from(&book.keep_bottom);
        self.top_sent.clone_from(&book.top_sent);
        self.top_sent_before.clone_from(&book.top_sent_before);
        self.top_shown.clone_from(&book.top_shown);
        self.skipping.clone_from(&book.skipping);
        self.drawing.clone_from(&book.drawing);
        self.picture_hash.clone_from(&book.picture_hash);
        self.bottom_hashes.clone_from(&book.bottom_hashes);
        self.bottom_first.clone_from(&book.bottom_first);
        self.bottom_skipped.clone_from(&book.bottom_skipped);
        self.screens_drawn.clone_from(&book.screens_drawn);
        self.skipping_frame.clone_from(&book.skipping_frame);
        self.skipped_targets.clone_from(&book.skipped_targets);
        self.both_screens.clone_from(&book.both_screens);
        self.bottom_held.clone_from(&book.bottom_held);
        self.misfired_at.clone_from(&book.misfired_at);
        self.misfires.clone_from(&book.misfires);
        self.bottom_redraws.clone_from(&book.bottom_redraws);
        self.bottom_full_rate.clone_from(&book.bottom_full_rate);
        self.skip_bottom.clone_from(&book.skip_bottom);
        self.skip_right_eye.clone_from(&book.skip_right_eye);
        self.right_buffers.clone_from(&book.right_buffers);
        self.shown_buffers.clone_from(&book.shown_buffers);
        self.twins.clone_from(&book.twins);
        self.stereo.clone_from(&book.stereo);
        self.left_eye.clone_from(&book.left_eye);
        self.right_eye_candidate.clone_from(&book.right_eye_candidate);
        self.right_eye_seen.clone_from(&book.right_eye_seen);
        self.right_eye_wait.clone_from(&book.right_eye_wait);
        self.right_eye_short.clone_from(&book.right_eye_short);
        self.right_eye_missed.clone_from(&book.right_eye_missed);
        self.period_target.clone_from(&book.period_target);
        self.skipped_bottom.clone_from(&book.skipped_bottom);
        self.bottom_from.clone_from(&book.bottom_from);
        self.right_eye_wrong.clone_from(&book.right_eye_wrong);
        self.skipped_at.clone_from(&book.skipped_at);
        self.bottom_shown.clone_from(&book.bottom_shown);
        self.bottom_pictures.clone_from(&book.bottom_pictures);
    }
}
