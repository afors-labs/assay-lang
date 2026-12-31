//! Which calls into other crates have which effects (reference §5.1). A call is matched by its
//! path (`std::thread::sleep`, `reqwest::…`): the first rule whose prefix it starts with, and
//! whose last segment is listed if the rule lists any, gives its effects. Only calls count;
//! naming a type (`PgPool` in a signature) has no effect.

struct Rule {
    prefix: &'static str,
    /// Only these functions or methods (the path's last segment); any, if empty.
    only: &'static [&'static str],
    effects: &'static [&'static str],
}

const fn r(prefix: &'static str, only: &'static [&'static str], effects: &'static [&'static str]) -> Rule {
    Rule { prefix, only, effects }
}

const FS_WRITES: &[&str] = &[
    "write",
    "write_all",
    "create",
    "create_dir",
    "create_dir_all",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "rename",
    "copy",
    "hard_link",
    "set_permissions",
    "set_len",
    "sync_all",
    "sync_data",
    "flush",
];

const RULES: &[Rule] = &[
    // The thread waits. `std`'s own modules move between releases (`sleep` is in
    // `std::thread::functions` today), so its rules name a public module and the function.
    r("std::thread::", &["sleep", "sleep_ms", "sleep_until", "park", "park_timeout"], &["blocks", "clock"]),
    r("std::thread::", &["join"], &["blocks"]),
    r(
        "std::sync::",
        &["recv", "recv_timeout", "recv_deadline", "wait", "wait_while", "wait_timeout", "wait_timeout_while"],
        &["blocks"],
    ),
    r("std::io::", &["read_line"], &["blocks"]),
    r("futures::executor::", &["block_on"], &["blocks"]),
    r("futures_executor::", &["block_on"], &["blocks"]),
    r("tokio::runtime::", &["block_on"], &["blocks"]),
    // Files.
    r("std::fs::", FS_WRITES, &["fs.write", "blocks"]),
    r("std::fs::", &[], &["fs.read", "blocks"]),
    r("tokio::fs::", FS_WRITES, &["fs.write"]),
    r("tokio::fs::", &[], &["fs.read"]),
    r("async_std::fs::", FS_WRITES, &["fs.write"]),
    r("async_std::fs::", &[], &["fs.read"]),
    // The network.
    r("std::net::", &[], &["net", "blocks"]),
    r("reqwest::blocking::", &[], &["net", "blocks"]),
    r("ureq::", &[], &["net", "blocks"]),
    r("attohttpc::", &[], &["net", "blocks"]),
    r("tokio::net::", &[], &["net"]),
    r("async_std::net::", &[], &["net"]),
    r("reqwest::", &[], &["net"]),
    r("hyper::server::", &[], &["http.serve"]),
    r("hyper::", &[], &["net"]),
    r("hyper_util::client::", &[], &["net"]),
    r("isahc::", &[], &["net"]),
    r("surf::", &[], &["net"]),
    r("tonic::transport::", &[], &["net"]),
    r("tungstenite::", &[], &["net"]),
    r("tokio_tungstenite::", &[], &["net"]),
    r("lettre::transport::", &[], &["net"]),
    // Serving HTTP.
    r("axum::serve", &[], &["http.serve"]),
    r("actix_web::server::", &[], &["http.serve"]),
    r("warp::server::", &[], &["http.serve"]),
    r("rocket::", &["launch", "ignite"], &["http.serve"]),
    r("poem::server::", &[], &["http.serve"]),
    r("tiny_http::", &[], &["http.serve"]),
    // Databases: any call into a client is access (which table, the facts don't know).
    r("postgres::", &[], &["db", "blocks"]),
    r("rusqlite::", &[], &["db", "blocks"]),
    r("diesel::", &[], &["db", "blocks"]),
    r("sqlx::", &[], &["db"]),
    r("sqlx_core::", &[], &["db"]),
    r("sqlx_postgres::", &[], &["db"]),
    r("sqlx_sqlite::", &[], &["db"]),
    r("sqlx_mysql::", &[], &["db"]),
    r("sqlx_macros::", &[], &["db"]),
    r("tokio_postgres::", &[], &["db"]),
    r("deadpool_postgres::", &[], &["db"]),
    r("sea_orm::", &[], &["db"]),
    r("mongodb::", &[], &["db"]),
    r("redis::", &[], &["db"]),
    r("sled::", &[], &["db"]),
    // The clock.
    r("std::time::", &["now", "elapsed"], &["clock"]),
    r("tokio::time::", &[], &["clock"]),
    r("chrono::", &["now", "today"], &["clock"]),
    r("time::", &["now_utc", "now_local"], &["clock"]),
    // Randomness: a seeded generator is pure, so only the entropy sources.
    r("rand::", &["thread_rng", "rng", "random", "from_entropy", "from_os_rng", "try_from_os_rng"], &["random"]),
    r("rand::rngs::thread::", &[], &["random"]),
    r("rand_core::", &["from_entropy", "from_os_rng", "try_from_os_rng"], &["random"]),
    r("rand_core::os::", &[], &["random"]),
    r("getrandom::", &[], &["random"]),
    r("uuid::", &["new_v4", "now_v7", "now_v1", "now_v6"], &["random"]),
    // The environment and processes.
    r("std::env::", &[], &["env"]),
    r("dotenvy::", &[], &["env", "fs.read"]),
    r("dotenv::", &[], &["env", "fs.read"]),
    r("std::process::", &["output", "status", "wait", "wait_with_output"], &["process", "blocks"]),
    r("std::process::", &["spawn", "exit", "abort"], &["process"]),
    r("tokio::process::", &["output", "status", "wait", "spawn"], &["process"]),
];

/// The effects a call to `path` has.
pub fn of(path: &str) -> &'static [&'static str] {
    let last = path.rsplit("::").next().unwrap_or(path);
    // `std` re-exports some of `core` and `alloc`; neither has effects, so only `std` is read.
    for rule in RULES {
        if path.starts_with(rule.prefix) && (rule.only.is_empty() || rule.only.contains(&last)) {
            return rule.effects;
        }
    }
    &[]
}

/// Whether a call takes a lock: what `std`, `tokio`, `parking_lot` and others name it.
pub fn takes_lock(owner: &str, method: &str) -> bool {
    match owner {
        "Mutex" | "ReentrantMutex" | "FairMutex" | "SpinMutex" => {
            matches!(
                method,
                "lock"
                    | "try_lock"
                    | "lock_owned"
                    | "try_lock_owned"
                    | "blocking_lock"
                    | "lock_arc"
                    | "try_lock_for"
                    | "try_lock_until"
            )
        }
        "RwLock" => matches!(
            method,
            "read"
                | "write"
                | "try_read"
                | "try_write"
                | "read_owned"
                | "write_owned"
                | "try_read_owned"
                | "try_write_owned"
                | "blocking_read"
                | "blocking_write"
                | "upgradable_read"
                | "read_arc"
                | "write_arc"
        ),
        _ => false,
    }
}

/// Whether a call opens a database transaction.
pub fn opens_transaction(path: &str) -> bool {
    let last = path.rsplit("::").next().unwrap_or(path);
    matches!(
        last,
        "begin"
            | "transaction"
            | "build_transaction"
            | "begin_transaction"
            | "start_transaction"
            | "begin_with"
            | "transaction_async"
    ) && of(path).contains(&"db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_have_effects() {
        assert_eq!(of("std::thread::functions::sleep"), &["blocks", "clock"]);
        assert_eq!(of("std::sync::mpsc::Receiver::recv"), &["blocks"]);
        assert!(of("std::thread::functions::spawn").is_empty());
        assert_eq!(of("std::fs::write"), &["fs.write", "blocks"]);
        assert_eq!(of("std::fs::read_to_string"), &["fs.read", "blocks"]);
        assert_eq!(of("std::net::tcp::TcpStream::connect"), &["net", "blocks"]);
        assert_eq!(of("reqwest::async_impl::client::Client::get"), &["net"]);
        assert_eq!(of("std::time::SystemTime::now"), &["clock"]);
        assert!(of("std::time::Duration::from_secs").is_empty());
        assert!(of("rand::rngs::std::StdRng::seed_from_u64").is_empty(), "a seeded generator is pure");
        assert!(of("rand_core::SeedableRng::seed_from_u64").is_empty());
        assert_eq!(of("rand_core::SeedableRng::from_entropy"), &["random"]);
        assert_eq!(of("rand::rngs::thread::ThreadRng::next_u64"), &["random"]);
        assert!(of("alloc::collections::btree::map::BTreeMap::get").is_empty());
        assert!(takes_lock("Mutex", "lock") && takes_lock("RwLock", "write") && !takes_lock("RefCell", "borrow_mut"));
        assert!(opens_transaction("sqlx_core::pool::Pool::begin") && !opens_transaction("std::sync::Mutex::lock"));
    }
}
