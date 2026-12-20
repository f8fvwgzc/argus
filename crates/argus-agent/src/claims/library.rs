//! Names that languages, their standard libraries, the system and databases
//! bring along. The code under review may never use them, and a text about it
//! can name them all the same ("`checked_add` would say so"). Only names that
//! can be taken for one of the project are here: those with `_` or an inner
//! capital, and the types a project may define under the same name. The list
//! need not be complete: a name is looked for here only after it was found
//! nowhere in the version.

const RUST: &str = "String Vec Option Result Error Box Rc Arc Cell RefCell Mutex RwLock Path PathBuf OsString OsStr CString \
    HashMap HashSet BTreeMap BTreeSet VecDeque BinaryHeap LinkedList OnceCell OnceLock LazyLock LazyCell Duration Instant \
    SystemTime Ordering Command Stdio File BufReader BufWriter BufRead TcpStream TcpListener UdpSocket PhantomData ManuallyDrop \
    MaybeUninit NonNull NonZero Iterator IntoIterator ExactSizeIterator DoubleEndedIterator FromIterator FromStr TryFrom TryInto \
    AsRef AsMut ToOwned ToString PartialEq PartialOrd FnMut FnOnce UnwindSafe AssertUnwindSafe RangeInclusive AtomicBool \
    AtomicUsize AtomicU64 AtomicPtr JoinHandle Condvar SyncSender SocketAddr IpAddr \
    as_ref as_mut as_str as_bytes as_slice as_deref as_deref_mut as_ptr as_millis as_secs as_nanos as_any ok_or ok_or_else \
    map_or map_or_else map_err and_then or_else is_some is_none is_some_and is_none_or is_ok is_ok_and is_err is_empty \
    is_ascii is_char_boundary to_string to_owned to_vec to_lowercase to_uppercase to_ascii_lowercase to_ascii_uppercase \
    into_iter into_inner into_boxed_slice into_bytes iter_mut filter_map flat_map take_while skip_while map_while step_by \
    sort_by sort_by_key sort_unstable sort_unstable_by sort_unstable_by_key sum_by dedup_by dedup_by_key min_by max_by \
    min_by_key max_by_key binary_search binary_search_by partition_point copy_from_slice clone_from_slice extend_from_slice \
    split_at split_at_mut split_off split_once rsplit_once split_whitespace split_terminator strip_prefix strip_suffix \
    trim_start trim_end trim_matches trim_start_matches trim_end_matches starts_with ends_with char_indices match_indices \
    from_str from_utf8 from_utf8_lossy from_utf8_unchecked from_fn from_iter from_raw_parts try_from try_into or_insert \
    or_insert_with or_default get_mut get_or_insert_with get_unchecked get_many_mut push_str push_back push_front pop_back \
    pop_front swap_remove retain_mut with_capacity shrink_to_fit drain_filter read_to_string read_to_end read_line read_exact \
    read_dir write_all write_str write_fmt create_dir create_dir_all remove_file remove_dir_all sync_all sync_data \
    catch_unwind resume_unwind panic_any available_parallelism spawn_blocking block_on block_in_place try_lock try_recv \
    recv_timeout try_iter sync_channel compare_exchange compare_exchange_weak fetch_add fetch_sub fetch_or fetch_and fetch_max \
    fetch_min fetch_update mem_take size_of size_of_val type_name type_name_of_val rem_euclid div_euclid div_ceil abs_diff \
    abs_sub leading_zeros trailing_zeros count_ones from_le_bytes from_be_bytes from_ne_bytes to_le_bytes to_be_bytes \
    duration_since elapsed_secs env_var var_os current_dir current_exe debug_assert debug_assert_eq assert_eq assert_ne \
    unreachable_unchecked include_str include_bytes cfg_attr derive_more non_exhaustive must_use track_caller no_mangle \
    select_nth_unstable select_nth_unstable_by assert_matches debug_assert_matches \
    parse_from try_parse try_parse_from deny_unknown_fields skip_serializing_if rename_all serde_json rust_toolchain";
const PYTHON: &str = "Exception BaseException ValueError TypeError KeyError IndexError AttributeError RuntimeError OSError IOError \
    FileNotFoundError PermissionError TimeoutError NotImplementedError ImportError ModuleNotFoundError StopIteration \
    StopAsyncIteration ZeroDivisionError UnicodeDecodeError UnicodeEncodeError RecursionError KeyboardInterrupt SystemExit \
    AssertionError ConnectionError DeprecationWarning UserWarning OrderedDict defaultdict Counter ChainMap NamedTuple TypedDict \
    TypeVar ParamSpec ClassVar ThreadPoolExecutor ProcessPoolExecutor SimpleNamespace MappingProxyType TemporaryDirectory \
    NamedTemporaryFile StringIO BytesIO JSONDecodeError CancelledError TaskGroup MagicMock AsyncMock isinstance issubclass \
    lru_cache cached_property functools_wraps contextmanager asynccontextmanager field_validator model_validator \
    post_init default_factory get_event_loop get_running_loop new_event_loop run_until_complete run_in_executor create_task \
    create_subprocess_exec wait_for as_completed to_thread ensure_future gather_exceptions return_exceptions check_output \
    check_call capture_output from_iterable zip_longest setdefault popitem fromkeys from_bytes to_bytes bit_length \
    removeprefix removesuffix splitlines casefold format_map exc_info stack_info format_exc print_exc raise_for_status \
    status_code json_dumps safe_load safe_dump yaml_load getLogger basicConfig getenv putenv add_argument parse_args \
    parse_known_args add_mutually_exclusive_group expanduser expandvars realpath abspath basename dirname splitext makedirs \
    rmtree copytree copyfileobj literal_eval import_module find_spec deepcopy assertEqual assertTrue assertFalse assertRaises \
    assertIn assertIsNone setUp tearDown setUpClass tearDownClass monkeypatch side_effect return_value assert_called_once \
    assert_called_with assert_called_once_with assert_not_called utcnow fromtimestamp fromisoformat isoformat strftime \
    strptime total_seconds site_packages from_env model_dump model_validate model_dump_json";
const SCRIPT: &str = "Array Object Function Promise Symbol Number Boolean BigInt Math JSON Date Map Set WeakMap WeakSet WeakRef Proxy \
    Reflect RegExp Buffer Intl TypedArray ArrayBuffer SharedArrayBuffer Uint8Array DataView TextEncoder TextDecoder URL \
    URLSearchParams AbortController AbortSignal AbortError EventEmitter EventTarget EventSource WebSocket XMLHttpRequest \
    FormData Headers Request Response ReadableStream WritableStream TransformStream MutationObserver ResizeObserver \
    IntersectionObserver CustomEvent HTMLElement Window Document Navigator SyntaxError RangeError ReferenceError AggregateError \
    forEach indexOf lastIndexOf findIndex findLast findLastIndex flatMap reduceRight isArray toString toFixed toISOString \
    toLocaleString toLowerCase toUpperCase charAt charCodeAt codePointAt startsWith endsWith padStart padEnd trimStart \
    trimEnd replaceAll matchAll fromEntries hasOwn hasOwnProperty getOwnPropertyNames defineProperty defineProperties \
    getPrototypeOf setPrototypeOf structuredClone queueMicrotask setTimeout clearTimeout setInterval clearInterval setImmediate \
    requestAnimationFrame cancelAnimationFrame requestIdleCallback allSettled parseInt parseFloat isNaN isInteger isFinite \
    isSafeInteger MAX_SAFE_INTEGER encodeURIComponent decodeURIComponent encodeURI addEventListener removeEventListener \
    dispatchEvent preventDefault stopPropagation getElementById querySelector querySelectorAll createElement appendChild \
    removeChild innerHTML outerHTML textContent innerText classList className dataset localStorage sessionStorage \
    dangerouslySetInnerHTML throwIfAborted useState useEffect useMemo useCallback useRef useContext useReducer \
    useLayoutEffect useTransition useDeferredValue useId useSyncExternalStore forwardRef createContext createRef readFile \
    readFileSync writeFile writeFileSync existsSync mkdirSync statSync unlinkSync createReadStream createHash randomUUID \
    randomBytes timingSafeEqual execSync execFile execFileSync spawnSync nextTick beforeEach afterEach beforeAll afterAll \
    toBe toEqual toStrictEqual toHaveBeenCalled toHaveBeenCalledWith toHaveBeenCalledTimes toThrow toContain mockReturnValue \
    mockResolvedValue mockImplementation node_modules strictNullChecks noImplicitAny esModuleInterop";
/// Of other languages, the shell, SQL, the environment; and names of products
/// and of ways to write a name.
const OTHER: &str = "GetEnv ReadAll WriteString Printf Println Sprintf Errorf Fprintf WaitGroup RWMutex ErrGroup \
    ArrayList HashTable StringBuilder NullPointerException IllegalArgumentException IllegalStateException equalsIgnoreCase \
    hashCode getClass CompletableFuture BigDecimal LocalDate LocalDateTime ConcurrentHashMap \
    ON_CONFLICT SQL_INJECTION LD_LIBRARY_PATH LD_PRELOAD DYLD_LIBRARY_PATH RUST_BACKTRACE RUST_LOG CARGO_HOME \
    CARGO_TARGET_DIR NODE_ENV NODE_OPTIONS GITHUB_TOKEN GITHUB_OUTPUT GITHUB_ENV OPENAI_API_KEY ANTHROPIC_API_KEY \
    XDG_CONFIG_HOME XDG_DATA_HOME NO_COLOR strncpy snprintf memcpy_s size_t ssize_t uint8_t uint16_t uint32_t uint64_t \
    int8_t int16_t int32_t int64_t ptr_t \
    JavaScript TypeScript GitHub GitLab OpenAI macOS iOS PostgreSQL MySQL MongoDB DynamoDB GraphQL FastAPI PyTorch NumPy \
    WebAssembly YouTube LinkedIn snake_case camelCase PascalCase UPPER_CASE SCREAMING_SNAKE_CASE";
/// Of the system and of databases, where no beginning tells them from a name of
/// the project.
const SYSTEM: &str =
    "LOCK_EX LOCK_SH LOCK_NB LOCK_UN MAP_SHARED MAP_PRIVATE MAP_ANONYMOUS MAP_ANON MAP_FIXED PROT_READ \
    PROT_WRITE PROT_EXEC PROT_NONE SEEK_SET SEEK_CUR SEEK_END FD_CLOEXEC CLOCK_MONOTONIC CLOCK_REALTIME INADDR_ANY \
    TCP_NODELAY EXIT_SUCCESS EXIT_FAILURE CREATE_NO_WINDOW CREATE_NEW_PROCESS_GROUP DETACHED_PROCESS GENERIC_READ \
    GENERIC_WRITE INVALID_HANDLE_VALUE LockFileEx CreateProcessW TerminateProcess GetLastError WaitForSingleObject \
    execve execvp waitpid copy_file_range sched_yield clock_gettime getaddrinfo \
    statement_timeout lock_timeout idle_in_transaction_session_timeout busy_timeout journal_mode foreign_keys \
    synchronous_commit work_mem maintenance_work_mem shared_buffers max_connections search_path row_security \
    wal_autocheckpoint wal_checkpoint row_number dense_rank string_agg array_agg json_agg jsonb_agg jsonb_set \
    jsonb_build_object json_extract json_object group_concat date_trunc gen_random_uuid uuid_generate_v4 to_tsvector \
    to_tsquery plainto_tsquery websearch_to_tsquery ts_rank ts_rank_cd last_insert_rowid last_insert_id \
    information_schema sqlite_master sqlite_schema cosine_distance hnsw ivfflat";
/// Beginnings of whole families of names.
const FAMILIES: [&str; 25] = [
    "checked_",
    "saturating_",
    "wrapping_",
    "overflowing_",
    "unwrap_",
    "expect_err",
    "pthread_",
    "pytest_",
    // Calls and constants of the system.
    "posix_",
    "epoll_",
    "io_uring_",
    "sched_",
    "O_",
    "S_I",
    "AF_",
    "PF_",
    "SO_",
    "SOCK_",
    "IPPROTO_",
    "EPOLL",
    "RLIMIT_",
    "WM_",
    // Of databases.
    "pg_",
    "sqlite3_",
    "mysql_",
];

/// True for a name that a language, its standard library, the system or a
/// database brings along.
pub(super) fn has(name: &str) -> bool {
    [RUST, PYTHON, SCRIPT, OTHER, SYSTEM]
        .iter()
        .any(|list| list.split_ascii_whitespace().any(|n| n == name))
        || FAMILIES.iter().any(|start| name.starts_with(start))
}
