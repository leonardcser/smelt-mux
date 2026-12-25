//! Which program runs in front in a terminal, as tmux tells it.

/// Its name. `holder` is the process that runs the program of the terminal, which
/// is its only child.
pub fn program(holder: u32) -> Option<String> {
    let child = system::child(holder)?;
    // The one in front may just have ended.
    let front = system::front(child).and_then(system::name);
    front.or_else(|| system::name(child))
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};

    use libc::{PROC_PIDTBSDINFO, c_int, proc_bsdinfo, proc_listchildpids, proc_pidinfo};

    pub fn child(of: u32) -> Option<u32> {
        let mut children: [libc::pid_t; 8] = [0; 8];
        let size = size_of_val(&children) as c_int;
        // SAFETY: it writes at most `size` bytes.
        unsafe { proc_listchildpids(of as libc::pid_t, children.as_mut_ptr().cast(), size) };
        let first = children.into_iter().find(|child| *child > 0)?;
        Some(first as u32)
    }

    fn about(process: u32) -> Option<proc_bsdinfo> {
        let size = size_of::<proc_bsdinfo>() as c_int;
        // SAFETY: it fills in a value that is all numbers, of the size it is told.
        unsafe {
            let mut about: proc_bsdinfo = zeroed();
            let to = (&raw mut about).cast();
            let written = proc_pidinfo(process as c_int, PROC_PIDTBSDINFO, 0, to, size);
            (written == size).then_some(about)
        }
    }

    pub fn front(process: u32) -> Option<u32> {
        Some(about(process)?.e_tpgid).filter(|group| *group > 0)
    }

    pub fn name(process: u32) -> Option<String> {
        let about = about(process)?;
        let text = |name: &[libc::c_char]| {
            let bytes: Vec<_> = name.iter().map(|byte| *byte as u8).collect();
            let text = CStr::from_bytes_until_nul(&bytes).ok()?;
            Some(text.to_string_lossy().into_owned()).filter(|text| !text.is_empty())
        };
        text(&about.pbi_name).or_else(|| text(&about.pbi_comm))
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::fs;

    pub fn child(of: u32) -> Option<u32> {
        // A child belongs to the thread that started it.
        let threads = fs::read_dir(format!("/proc/{of}/task")).ok()?;
        threads.flatten().find_map(|thread| {
            let children = fs::read_to_string(thread.path().join("children")).ok()?;
            children.split_whitespace().next()?.parse().ok()
        })
    }

    pub fn front(process: u32) -> Option<u32> {
        let about = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
        // Its name comes first, in parentheses, and may contain anything.
        let (_, rest) = about.rsplit_once(')')?;
        let group: i32 = rest.split_whitespace().nth(5)?.parse().ok()?;
        group.try_into().ok().filter(|group| *group > 0)
    }

    pub fn name(process: u32) -> Option<String> {
        let line = fs::read(format!("/proc/{process}/cmdline")).ok()?;
        let program = line.split(|byte| *byte == 0 || *byte == b' ').next()?;
        let program = String::from_utf8_lossy(program);
        // A login shell has a dash in front.
        let name = program.rsplit('/').next()?.trim_start_matches('-');
        (!name.is_empty()).then(|| name.to_owned())
    }
}
