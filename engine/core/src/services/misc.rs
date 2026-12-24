//! small services that need only a handful of commands to keep a title moving.

use crate::kernel::ipc::{CommandBuffer, Header};
use crate::System;
use zakuro_cpu::Bus;

/// what am answers for a title that is not installed.
const TITLE_NOT_FOUND: u32 = 0xD8A0_83FA;

/// the size of a content's or a title's description, as AM writes it.
const INFO_SIZE: u32 = 0x18;

pub fn handle(
    system: &mut System,
    buffer: &CommandBuffer,
    header: Header,
    service: &str,
) -> bool {
    let command = header.command_id();
    match service {
        // -- Power and shell state ------------------------------------------
        "ptm:u" | "ptm:s" | "ptm:sysm" | "ptm:play" => match command {
            // GetAdapterState, 1 = plugged in / GetShellState, 1 = open.
            0x0005 | 0x0006 => {
                buffer.reply(&mut system.memory, command, &[1]);
                true
            }
            // GetBatteryLevel, 5 = full.
            0x0007 => {
                buffer.reply(&mut system.memory, command, &[5]);
                true
            }
            // GetBatteryChargeState, not charging.
            0x0008 => {
                buffer.reply(&mut system.memory, command, &[0]);
                true
            }
            // GetPedometerState / GetTotalStepCount
            0x0009 | 0x000C => {
                buffer.reply(&mut system.memory, command, &[0]);
                true
            }
            // GetStepHistory(hours, start time, buffer), no steps in any of
            // those hours
            0x000B => {
                let hours = buffer.get(&mut system.memory, 1).min(0x8000);
                let pointer = buffer.get(&mut system.memory, 5);
                system.memory.write_bytes(pointer, &vec![0; hours as usize * 2]);
                buffer.reply(&mut system.memory, command, &[]);
                true
            }
            _ => false,
        },

        // -- Network daemons ------------------------------------------------
        "ndm:u" => match command {
            // EnterExclusiveState / LeaveExclusiveState / SuspendDaemons /
            // ResumeDaemons / OverrideDefaultDaemons, all no-ops offline.
            0x0001 | 0x0002 | 0x0006 | 0x0007 | 0x0008 | 0x0009 | 0x000A | 0x000E | 0x0014 => {
                buffer.reply(&mut system.memory, command, &[]);
                true
            }
            _ => false,
        },

        // -- Installed titles -----------------------------------------------
        // the DLC beside the game is installed, a title asking about another
        // hears it is not there instead of reading an empty description
        "am:app" => match command {
            // GetDLCContentInfoCount(media type, title id), and
            // GetNumExistingContentInfos, those in the file
            0x1001 | 0x100B => {
                let title_id = read_u64(system, buffer, 2);
                let count = dlc(system, title_id).map(|dlc| listed(dlc, command == 0x100B).count() as u32);
                answer(system, buffer, command, count);
                true
            }
            // FindDLCContentInfos(media type, title id, count, the indices,
            // where their infos go)
            0x1002 => {
                let title_id = read_u64(system, buffer, 2);
                let [count, indices, out] = [4, 6, 8].map(|at| buffer.get(&mut system.memory, at));
                let wanted: Vec<u16> = (0..count.min(0x1_0000)).map(|i| system.memory.read16(indices + i * 2)).collect();
                match dlc(system, title_id).map(|dlc| wanted.iter().map(|&index| dlc.content(index)).collect::<Vec<_>>()) {
                    Some(contents) => {
                        for (i, content) in contents.iter().enumerate() {
                            if let Some(content) = content {
                                write_content_info(system, out + i as u32 * INFO_SIZE, content);
                            }
                        }
                        buffer.reply(&mut system.memory, command, &[]);
                    }
                    None => buffer.reply_error(&mut system.memory, command, TITLE_NOT_FOUND),
                }
                true
            }
            // ListDLCContentInfos(count, media type, title id, first, where
            // the infos go), how many it wrote, and ListExistingContentInfos
            0x1003 | 0x100C => {
                let title_id = read_u64(system, buffer, 3);
                let [count, first, out] = [1, 5, 7].map(|at| buffer.get(&mut system.memory, at));
                let contents: Option<Vec<_>> = dlc(system, title_id).map(|dlc| listed(dlc, command == 0x100C).skip(first as usize).take(count as usize).copied().collect());
                for (i, content) in contents.iter().flatten().enumerate() {
                    write_content_info(system, out + i as u32 * INFO_SIZE, content);
                }
                answer(system, buffer, command, contents.map(|contents| contents.len() as u32));
                true
            }
            // GetDLCTitleInfos(media type, count, the title ids, where their
            // infos go)
            0x1005 => {
                let [count, ids, out] = [2, 4, 6].map(|at| buffer.get(&mut system.memory, at));
                let mut missing = false;
                for i in 0..count.min(0x1_0000) {
                    let title_id = system.memory.read32(ids + i * 8) as u64 | (system.memory.read32(ids + i * 8 + 4) as u64) << 32;
                    match dlc(system, title_id).map(|dlc| dlc.version) {
                        Some(version) => write_title_info(system, out + i * INFO_SIZE, title_id, version, 0x40),
                        None => missing = true,
                    }
                }
                if missing {
                    buffer.reply_error(&mut system.memory, command, TITLE_NOT_FOUND);
                } else {
                    buffer.reply(&mut system.memory, command, &[]);
                }
                true
            }
            // GetNumDataTitleTickets(title id), one for the DLC
            0x1006 => {
                let title_id = read_u64(system, buffer, 1);
                let tickets = dlc(system, title_id).map(|_| 1);
                answer(system, buffer, command, tickets);
                true
            }
            // ListDataTitleTicketInfos(count, title id, first, where they go)
            0x1007 => {
                let title_id = read_u64(system, buffer, 2);
                let [count, first, out] = [1, 4, 6].map(|at| buffer.get(&mut system.memory, at));
                let version = dlc(system, title_id).map(|dlc| dlc.version).filter(|_| first == 0 && count > 0);
                if let Some(version) = version {
                    write_title_info(system, out, title_id, version, 0);
                }
                buffer.reply(&mut system.memory, command, &[version.is_some() as u32]);
                true
            }
            // IsDataTitleInUse
            0x1009 => {
                buffer.reply_error(&mut system.memory, command, TITLE_NOT_FOUND);
                true
            }
            _ => false,
        },

        // -- Accounts, background downloads and http ------------------------
        // setting a session up works offline, only its requests need the
        // network
        "act:u" | "act:a" | "boss:U" | "boss:P" | "http:C" => match command {
            0x0001 => {
                buffer.reply(&mut system.memory, command, &[]);
                true
            }
            // GetUuid(slot, unique id), the account's UUID, which works
            // offline: Minecraft panics without one
            0x000E if service.starts_with("act") => {
                buffer.reply(&mut system.memory, command, &ACCOUNT_UUID);
                true
            }
            _ => false,
        },

        _ => false,
    }
}

/// the one account's UUID, the same on every run.
const ACCOUNT_UUID: [u32; 4] = [0x5A61_6B75, 0x726F_4000, 0x8000_0000, 0x0000_0001];

fn read_u64(system: &mut System, buffer: &CommandBuffer, index: u32) -> u64 {
    buffer.get(&mut system.memory, index) as u64 | (buffer.get(&mut system.memory, index + 1) as u64) << 32
}

fn dlc(system: &System, title_id: u64) -> Option<&zakuro_fs::Dlc> {
    system.title.as_ref()?.dlc().filter(|dlc| dlc.title_id == title_id)
}

fn listed(dlc: &zakuro_fs::Dlc, held: bool) -> impl Iterator<Item = &zakuro_fs::Content> {
    dlc.contents.iter().filter(move |content| !held || content.offset.is_some())
}

/// a count, or that there is no such title.
fn answer(system: &mut System, buffer: &CommandBuffer, command: u16, count: Option<u32>) {
    match count {
        Some(count) => buffer.reply(&mut system.memory, command, &[count]),
        None => buffer.reply_error(&mut system.memory, command, TITLE_NOT_FOUND),
    }
}

/// writes a content's index, type, id and size, that it is owned, and that
/// it is there when the file holds it.
fn write_content_info(system: &mut System, at: u32, content: &zakuro_fs::Content) {
    let ownership = 2 | content.offset.is_some() as u32;
    let words = [content.index as u32 | (content.flags as u32) << 16, content.id, content.size as u32, (content.size >> 32) as u32, ownership, 0];
    for (i, word) in words.into_iter().enumerate() {
        system.memory.write32(at + i as u32 * 4, word);
    }
}

fn write_title_info(system: &mut System, at: u32, title_id: u64, version: u16, kind: u32) {
    for (i, word) in [title_id as u32, (title_id >> 32) as u32, 0, 0, version as u32, kind].into_iter().enumerate() {
        system.memory.write32(at + i as u32 * 4, word);
    }
}
