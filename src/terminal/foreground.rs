//! Which program runs in front in a terminal, as tmux tells it.

pub use system::cwd;

/// Its process and its name. `holder` is the process that runs the program of
/// the terminal, which is its only child.
pub fn program(holder: u32) -> Option<(u32, String)> {
    let child = *system::children(holder).first()?;
    let named = |process| Some((process, system::name(process)?));
    // The first one of a pipe may have ended before the others.
    let front = system::front(child).and_then(|group| {
        let others = || system::members(group, child).into_iter().rev();
        named(group).or_else(|| others().find_map(named))
    });
    front.or_else(|| named(child))
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::CStr;
    use std::mem::{size_of, zeroed};

    use libc::{
        PROC_PIDT_SHORTBSDINFO, PROC_PIDTBSDINFO, c_char, c_int, c_void, pid_t, proc_bsdinfo,
        proc_bsdshortinfo, proc_listchildpids, proc_listpgrppids, proc_pidinfo,
    };

    type List = unsafe extern "C" fn(pid_t, *mut c_void, c_int) -> c_int;

    fn listed(list: List, of: u32) -> Vec<u32> {
        let mut found: [pid_t; 32] = [0; 32];
        let size = size_of_val(&found) as c_int;
        // SAFETY: it writes at most `size` bytes.
        unsafe { list(of as pid_t, found.as_mut_ptr().cast(), size) };
        let found = found.into_iter().filter(|process| *process > 0);
        found.map(|process| process as u32).collect()
    }

    pub fn children(of: u32) -> Vec<u32> {
        listed(proc_listchildpids, of)
    }

    pub fn members(group: u32, _shell: u32) -> Vec<u32> {
        listed(proc_listpgrppids, group)
    }

    /// What the system tells of a process in a `T`, which must be the one for
    /// `kind` and valid if it is all zeros.
    unsafe fn about<T>(process: u32, kind: c_int) -> Option<T> {
        let size = size_of::<T>() as c_int;
        // SAFETY: it writes at most `size` bytes.
        unsafe {
            let mut about: T = zeroed();
            let to = (&raw mut about).cast();
            let written = proc_pidinfo(process as c_int, kind, 0, to, size);
            (written == size).then_some(about)
        }
    }

    pub fn front(process: u32) -> Option<u32> {
        // SAFETY: the type is the one for this kind and all numbers.
        let about: proc_bsdinfo = unsafe { about(process, PROC_PIDTBSDINFO)? };
        Some(about.e_tpgid).filter(|group| *group > 0)
    }

    pub fn name(process: u32) -> Option<String> {
        // SAFETY: the types are the ones for these kinds and all numbers.
        let (long, short): (Option<proc_bsdinfo>, Option<proc_bsdshortinfo>) = unsafe {
            (
                about(process, PROC_PIDTBSDINFO),
                about(process, PROC_PIDT_SHORTBSDINFO),
            )
        };
        // Of a process of another user, only the short one is told.
        long.and_then(|about| text(&about.pbi_name).or_else(|| text(&about.pbi_comm)))
            .or_else(|| text(&short?.pbsi_comm))
    }

    pub fn cwd(process: u32) -> Option<String> {
        // SAFETY: this flavor writes a proc_vnodepathinfo of integer fields and paths.
        let info: libc::proc_vnodepathinfo =
            unsafe { about(process, libc::PROC_PIDVNODEPATHINFO)? };
        text(info.pvi_cdir.vip_path.as_flattened())
    }

    fn text(name: &[c_char]) -> Option<String> {
        let bytes: Vec<_> = name.iter().map(|byte| *byte as u8).collect();
        let text = CStr::from_bytes_until_nul(&bytes).ok()?.to_string_lossy();
        (!text.is_empty()).then(|| text.into_owned())
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::fs;

    pub fn cwd(process: u32) -> Option<String> {
        let cwd = fs::read_link(format!("/proc/{process}/cwd")).ok()?;
        let path = cwd.display().to_string();
        if path.ends_with(" (deleted)") && !cwd.is_dir() {
            return None;
        }
        Some(path)
    }

    pub fn children(of: u32) -> Vec<u32> {
        // A child belongs to the thread that started it.
        let threads = fs::read_dir(format!("/proc/{of}/task"));
        let threads = threads.into_iter().flatten().flatten();
        let children = threads.filter_map(|it| fs::read_to_string(it.path().join("children")).ok());
        let children = children.flat_map(|line| {
            let ids = line.split_whitespace().filter_map(|id| id.parse().ok());
            ids.collect::<Vec<_>>()
        });
        children.collect()
    }

    /// The processes that `shell` runs in a group.
    pub fn members(group: u32, shell: u32) -> Vec<u32> {
        let mut children = children(shell);
        children.retain(|child| number(*child, 2) == Some(group));
        children
    }

    pub fn front(process: u32) -> Option<u32> {
        number(process, 5)
    }

    /// One of the numbers about a process that `proc(5)` lists after its name. None
    /// if it is not positive.
    fn number(process: u32, at: usize) -> Option<u32> {
        let about = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
        // The name is in parentheses, and may contain anything.
        let (_, rest) = about.rsplit_once(')')?;
        let number = rest.split_whitespace().nth(at)?.parse().ok()?;
        (number > 0).then_some(number)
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
