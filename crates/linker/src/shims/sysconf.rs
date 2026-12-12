use std::ffi::{c_int, c_long};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SysconfAction {
    Glibc(c_int),
    Value(c_long),
}

fn translate_sysconf(name: c_int) -> Option<SysconfAction> {
    let sc = match name {
        0x0000 => libc::_SC_ARG_MAX,
        0x0001 => libc::_SC_BC_BASE_MAX,
        0x0002 => libc::_SC_BC_DIM_MAX,
        0x0003 => libc::_SC_BC_SCALE_MAX,
        0x0004 => libc::_SC_BC_STRING_MAX,
        0x0005 => libc::_SC_CHILD_MAX,
        0x0006 => libc::_SC_CLK_TCK,
        0x0007 => libc::_SC_COLL_WEIGHTS_MAX,
        0x0008 => libc::_SC_EXPR_NEST_MAX,
        0x0009 => libc::_SC_LINE_MAX,
        0x000a => libc::_SC_NGROUPS_MAX,
        0x000b => libc::_SC_OPEN_MAX,
        0x000c => libc::_SC_PASS_MAX,
        0x000d => libc::_SC_2_C_BIND,
        0x000e => libc::_SC_2_C_DEV,
        0x000f => libc::_SC_2_C_VERSION,
        0x0010 => libc::_SC_2_CHAR_TERM,
        0x0011 => libc::_SC_2_FORT_DEV,
        0x0012 => libc::_SC_2_FORT_RUN,
        0x0013 => libc::_SC_2_LOCALEDEF,
        0x0014 => libc::_SC_2_SW_DEV,
        0x0015 => libc::_SC_2_UPE,
        0x0016 => libc::_SC_2_VERSION,
        0x0017 => libc::_SC_JOB_CONTROL,
        0x0018 => libc::_SC_SAVED_IDS,
        0x0019 => libc::_SC_VERSION,
        0x001a => libc::_SC_RE_DUP_MAX,
        0x001b => libc::_SC_STREAM_MAX,
        0x001c => libc::_SC_TZNAME_MAX,
        0x001d => libc::_SC_XOPEN_CRYPT,
        0x001e => libc::_SC_XOPEN_ENH_I18N,
        0x001f => libc::_SC_XOPEN_SHM,
        0x0020 => libc::_SC_XOPEN_VERSION,
        0x0021 => libc::_SC_XOPEN_XCU_VERSION,
        0x0022 => libc::_SC_XOPEN_REALTIME,
        0x0023 => libc::_SC_XOPEN_REALTIME_THREADS,
        0x0024 => libc::_SC_XOPEN_LEGACY,
        0x0025 => libc::_SC_ATEXIT_MAX,
        0x0026 => libc::_SC_IOV_MAX,
        0x0027 | 0x0028 => libc::_SC_PAGESIZE,
        0x0029 => libc::_SC_XOPEN_UNIX,
        0x002a => libc::_SC_XBS5_ILP32_OFF32,
        0x002b => libc::_SC_XBS5_ILP32_OFFBIG,
        0x002c => libc::_SC_XBS5_LP64_OFF64,
        0x002d => libc::_SC_XBS5_LPBIG_OFFBIG,
        0x002e => libc::_SC_AIO_LISTIO_MAX,
        0x002f => libc::_SC_AIO_MAX,
        0x0030 => libc::_SC_AIO_PRIO_DELTA_MAX,
        0x0031 => libc::_SC_DELAYTIMER_MAX,
        0x0032 => libc::_SC_MQ_OPEN_MAX,
        0x0033 => libc::_SC_MQ_PRIO_MAX,
        0x0034 => libc::_SC_RTSIG_MAX,
        0x0035 => libc::_SC_SEM_NSEMS_MAX,
        0x0036 => libc::_SC_SEM_VALUE_MAX,
        0x0037 => libc::_SC_SIGQUEUE_MAX,
        0x0038 => libc::_SC_TIMER_MAX,
        0x0039 => libc::_SC_ASYNCHRONOUS_IO,
        0x003a => libc::_SC_FSYNC,
        0x003b => libc::_SC_MAPPED_FILES,
        0x003c => libc::_SC_MEMLOCK,
        0x003d => libc::_SC_MEMLOCK_RANGE,
        0x003e => libc::_SC_MEMORY_PROTECTION,
        0x003f => libc::_SC_MESSAGE_PASSING,
        0x0040 => libc::_SC_PRIORITIZED_IO,
        0x0041 => libc::_SC_PRIORITY_SCHEDULING,
        0x0042 => libc::_SC_REALTIME_SIGNALS,
        0x0043 => libc::_SC_SEMAPHORES,
        0x0044 => libc::_SC_SHARED_MEMORY_OBJECTS,
        0x0045 => libc::_SC_SYNCHRONIZED_IO,
        0x0046 => libc::_SC_TIMERS,
        0x0047 => libc::_SC_GETGR_R_SIZE_MAX,
        0x0048 => libc::_SC_GETPW_R_SIZE_MAX,
        0x0049 => libc::_SC_LOGIN_NAME_MAX,
        0x004a => libc::_SC_THREAD_DESTRUCTOR_ITERATIONS,
        0x004b => libc::_SC_THREAD_KEYS_MAX,
        // matches pthread_attr_setstacksize minimum in pthread.rs
        0x004c => return Some(SysconfAction::Value(131_072)),
        0x004d => libc::_SC_THREAD_THREADS_MAX,
        0x004e => libc::_SC_TTY_NAME_MAX,
        0x004f => libc::_SC_THREADS,
        0x0050 => libc::_SC_THREAD_ATTR_STACKADDR,
        0x0051 => libc::_SC_THREAD_ATTR_STACKSIZE,
        0x0052 => libc::_SC_THREAD_PRIORITY_SCHEDULING,
        0x0053 => libc::_SC_THREAD_PRIO_INHERIT,
        0x0054 => libc::_SC_THREAD_PRIO_PROTECT,
        0x0055 => libc::_SC_THREAD_SAFE_FUNCTIONS,
        0x0060 => libc::_SC_NPROCESSORS_CONF,
        0x0061 => libc::_SC_NPROCESSORS_ONLN,
        0x0062 => libc::_SC_PHYS_PAGES,
        0x0063 => libc::_SC_AVPHYS_PAGES,
        0x0064 => libc::_SC_MONOTONIC_CLOCK,
        0x0065 => libc::_SC_2_PBS,
        0x0066 => libc::_SC_2_PBS_ACCOUNTING,
        0x0067 => libc::_SC_2_PBS_CHECKPOINT,
        0x0068 => libc::_SC_2_PBS_LOCATE,
        0x0069 => libc::_SC_2_PBS_MESSAGE,
        0x006a => libc::_SC_2_PBS_TRACK,
        0x006b => libc::_SC_ADVISORY_INFO,
        0x006c => libc::_SC_BARRIERS,
        0x006d => libc::_SC_CLOCK_SELECTION,
        0x006e => libc::_SC_CPUTIME,
        0x006f => libc::_SC_HOST_NAME_MAX,
        0x0070 => libc::_SC_IPV6,
        0x0071 => libc::_SC_RAW_SOCKETS,
        0x0072 => libc::_SC_READER_WRITER_LOCKS,
        0x0073 => libc::_SC_REGEXP,
        0x0074 => libc::_SC_SHELL,
        0x0075 => libc::_SC_SPAWN,
        0x0076 => libc::_SC_SPIN_LOCKS,
        0x0077 => libc::_SC_SPORADIC_SERVER,
        0x0078 => libc::_SC_SS_REPL_MAX,
        0x0079 => libc::_SC_SYMLOOP_MAX,
        0x007a => libc::_SC_THREAD_CPUTIME,
        0x007b => libc::_SC_THREAD_PROCESS_SHARED,
        0x007c => libc::_SC_THREAD_ROBUST_PRIO_INHERIT,
        0x007d => libc::_SC_THREAD_ROBUST_PRIO_PROTECT,
        0x007e => libc::_SC_THREAD_SPORADIC_SERVER,
        0x007f => libc::_SC_TIMEOUTS,
        0x0080 => libc::_SC_TRACE,
        0x0081 => libc::_SC_TRACE_EVENT_FILTER,
        0x0082 => libc::_SC_TRACE_EVENT_NAME_MAX,
        0x0083 => libc::_SC_TRACE_INHERIT,
        0x0084 => libc::_SC_TRACE_LOG,
        0x0085 => libc::_SC_TRACE_NAME_MAX,
        0x0086 => libc::_SC_TRACE_SYS_MAX,
        0x0087 => libc::_SC_TRACE_USER_EVENT_MAX,
        0x0088 => libc::_SC_TYPED_MEMORY_OBJECTS,
        0x0089 => libc::_SC_V7_ILP32_OFF32,
        0x008a => libc::_SC_V7_ILP32_OFFBIG,
        0x008b => libc::_SC_V7_LP64_OFF64,
        0x008c => libc::_SC_V7_LPBIG_OFFBIG,
        0x008d => libc::_SC_XOPEN_STREAMS,
        // _SC_XOPEN_UUCP: unsupported on Android, returns -1 without setting errno
        0x008e => return Some(SysconfAction::Value(-1)),
        0x008f => libc::_SC_LEVEL1_ICACHE_SIZE,
        0x0090 => libc::_SC_LEVEL1_ICACHE_ASSOC,
        0x0091 => libc::_SC_LEVEL1_ICACHE_LINESIZE,
        0x0092 => libc::_SC_LEVEL1_DCACHE_SIZE,
        0x0093 => libc::_SC_LEVEL1_DCACHE_ASSOC,
        0x0094 => libc::_SC_LEVEL1_DCACHE_LINESIZE,
        0x0095 => libc::_SC_LEVEL2_CACHE_SIZE,
        0x0096 => libc::_SC_LEVEL2_CACHE_ASSOC,
        0x0097 => libc::_SC_LEVEL2_CACHE_LINESIZE,
        0x0098 => libc::_SC_LEVEL3_CACHE_SIZE,
        0x0099 => libc::_SC_LEVEL3_CACHE_ASSOC,
        0x009a => libc::_SC_LEVEL3_CACHE_LINESIZE,
        0x009b => libc::_SC_LEVEL4_CACHE_SIZE,
        0x009c => libc::_SC_LEVEL4_CACHE_ASSOC,
        0x009d => libc::_SC_LEVEL4_CACHE_LINESIZE,
        // _SC_NSIG (Android API 37+)
        0x009e => return Some(SysconfAction::Value(65)),
        _ => return None,
    };
    Some(SysconfAction::Glibc(sc))
}

/// translates Android Bionic `_SC_*` constants (`bits/sysconf.h`) to glibc `sysconf`
pub(crate) unsafe extern "C" fn bionic_sysconf(name: c_int) -> c_long {
    match translate_sysconf(name) {
        Some(SysconfAction::Glibc(sc)) => unsafe { libc::sysconf(sc) },
        Some(SysconfAction::Value(v)) => v,
        None => {
            eprintln!("[bionic] unmapped sysconf({name:#x})");
            unsafe { *libc::__errno_location() = libc::EINVAL };
            -1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sysconf_maps_bionic_table_and_rejects_invalid() {
        assert_eq!(unsafe { bionic_sysconf(0x0027) }, unsafe {
            libc::sysconf(libc::_SC_PAGESIZE)
        });
        assert_eq!(unsafe { bionic_sysconf(0x0061) }, unsafe {
            libc::sysconf(libc::_SC_NPROCESSORS_ONLN)
        });
        assert_eq!(unsafe { bionic_sysconf(0x004c) }, 131_072);
        assert_eq!(unsafe { bionic_sysconf(0x009e) }, 65);

        unsafe { *libc::__errno_location() = 0 };
        assert_eq!(unsafe { bionic_sysconf(0x008e) }, -1);
        assert_eq!(unsafe { *libc::__errno_location() }, 0);

        for code in (0x0000..=0x0055).chain(0x0060..=0x009e) {
            assert!(
                translate_sysconf(code).is_some(),
                "missing Bionic sysconf mapping for {code:#x}"
            );
        }
        for code in (0x0056..=0x005f).chain([-1, 0x009f, 0x7fff]) {
            assert_eq!(translate_sysconf(code), None);
        }

        assert_eq!(unsafe { bionic_sysconf(0x0056) }, -1);
        assert_eq!(unsafe { *libc::__errno_location() }, libc::EINVAL);
        assert_eq!(unsafe { bionic_sysconf(0x7fff) }, -1);
        assert_eq!(unsafe { *libc::__errno_location() }, libc::EINVAL);
    }
}
