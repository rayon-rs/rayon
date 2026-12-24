use rayon_core::ThreadPoolBuilder;
use std::io::{Error, ErrorKind};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_basic() {
    static JOIN_HANDLES: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());
    let pool = ThreadPoolBuilder::new()
        .num_threads(2)
        .use_current_thread()
        .spawn_handler(|builder| {
            let handle = thread::Builder::new().spawn(|| builder.run())?;
            JOIN_HANDLES.lock().unwrap().push(handle);
            Ok(())
        })
        .build()
        .unwrap();
    assert_eq!(rayon_core::current_thread_index(), Some(0));
    assert_eq!(
        JOIN_HANDLES.lock().unwrap().len(),
        1,
        "Should only spawn one extra thread"
    );

    let another_pool = ThreadPoolBuilder::new()
        .num_threads(2)
        .use_current_thread()
        .build();
    assert!(
        another_pool.is_err(),
        "Should error if the thread is already part of a pool"
    );

    let pair = Arc::new((Mutex::new(false), Condvar::new()));
    let pair2 = Arc::clone(&pair);
    pool.spawn(move || {
        assert_ne!(rayon_core::current_thread_index(), Some(0));
        // This should execute even if the current thread is blocked, since we have two threads in
        // the pool.
        let (started, condvar) = &*pair2;
        *started.lock().unwrap() = true;
        condvar.notify_one();
    });

    let _guard = pair
        .1
        .wait_while(pair.0.lock().unwrap(), |ran| !*ran)
        .unwrap();
    std::mem::drop(pool); // Drop the pool.

    // Wait until all threads have actually exited. This is not really needed, other than to
    // reduce noise of leak-checking tools.
    for handle in std::mem::take(&mut *JOIN_HANDLES.lock().unwrap()) {
        let _ = handle.join();
    }
}

fn join_spawned(handles: &Mutex<Vec<JoinHandle<()>>>) {
    for handle in std::mem::take(&mut *handles.lock().unwrap()) {
        handle.join().unwrap();
    }
}

fn assert_global_pool_works() {
    assert_eq!(rayon_core::current_thread_index(), None);
    assert_eq!(rayon_core::join(|| 1, || 2), (1, 2));

    let (tx, rx) = mpsc::channel();
    rayon_core::spawn(move || tx.send(()).unwrap());
    rx.recv_timeout(Duration::from_secs(5))
        .expect("global pool spawn should complete");
}

fn assert_use_current_thread_build_succeeds() {
    let handles = Mutex::new(Vec::new());
    let pool = ThreadPoolBuilder::new()
        .num_threads(2)
        .use_current_thread()
        .spawn_handler(|builder| {
            let handle = thread::Builder::new().spawn(|| builder.run())?;
            handles.lock().unwrap().push(handle);
            Ok(())
        })
        .build()
        .expect("current thread should be free after a failed build");
    assert_eq!(rayon_core::current_thread_index(), Some(0));
    pool.install(|| {
        assert_eq!(rayon_core::join(|| 1, || 2), (1, 2));
    });
    drop(pool);
    join_spawned(&handles);
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_single_thread() {
    thread::spawn(|| {
        let pool = ThreadPoolBuilder::new()
            .num_threads(1)
            .use_current_thread()
            .build()
            .unwrap();
        assert_eq!(rayon_core::current_thread_index(), Some(0));
        assert_eq!(pool.current_num_threads(), 1);
        pool.install(|| {
            assert_eq!(rayon_core::join(|| 1, || 2), (1, 2));
        });
        drop(pool);
    })
    .join()
    .unwrap();
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_spawn_handler_sees_current_pool() {
    thread::spawn(|| {
        let handles = Mutex::new(Vec::new());
        let pool = ThreadPoolBuilder::new()
            .num_threads(2)
            .use_current_thread()
            .spawn_handler(|builder| {
                assert_eq!(rayon_core::current_thread_index(), Some(0));
                assert_eq!(rayon_core::current_num_threads(), 2);

                let nested = ThreadPoolBuilder::new()
                    .num_threads(1)
                    .use_current_thread()
                    .build();
                let err = nested.expect_err("nested use_current_thread build should fail");
                assert_eq!(
                    err.to_string(),
                    "The current thread is already part of another thread pool."
                );

                let handle = thread::Builder::new().spawn(|| builder.run())?;
                handles.lock().unwrap().push(handle);
                Ok(())
            })
            .build()
            .expect("outer use_current_thread build should succeed");
        assert_eq!(rayon_core::current_thread_index(), Some(0));
        pool.install(|| {
            assert_eq!(rayon_core::join(|| 1, || 2), (1, 2));
        });
        drop(pool);
        join_spawned(&handles);
    })
    .join()
    .unwrap();
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_failed_build_cleans_up() {
    thread::spawn(|| {
        let handles = Mutex::new(Vec::new());
        let mut spawned = 0;
        let result = ThreadPoolBuilder::new()
            .num_threads(2)
            .use_current_thread()
            .spawn_handler(|builder| {
                spawned += 1;
                if spawned == 1 {
                    return Err(Error::from(ErrorKind::WouldBlock));
                }
                let handle = thread::Builder::new().spawn(|| builder.run())?;
                handles.lock().unwrap().push(handle);
                Ok(())
            })
            .build();
        assert!(result.is_err());
        join_spawned(&handles);

        assert_global_pool_works();
        assert_use_current_thread_build_succeeds();
    })
    .join()
    .unwrap();
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_failed_build_after_partial_spawn_cleans_up() {
    thread::spawn(|| {
        let handles = Mutex::new(Vec::new());
        let mut spawned = 0;
        let result = ThreadPoolBuilder::new()
            .num_threads(3)
            .use_current_thread()
            .spawn_handler(|builder| {
                spawned += 1;
                if spawned == 2 {
                    return Err(Error::from(ErrorKind::WouldBlock));
                }
                let handle = thread::Builder::new().spawn(|| builder.run())?;
                handles.lock().unwrap().push(handle);
                Ok(())
            })
            .build();
        assert!(result.is_err());
        join_spawned(&handles);

        assert_global_pool_works();
        assert_use_current_thread_build_succeeds();
    })
    .join()
    .unwrap();
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
fn use_current_thread_failed_build_keeps_fifo_jobs_valid() {
    thread::spawn(|| {
        let handles = Mutex::new(Vec::new());
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let (fifo_tx, fifo_rx) = mpsc::channel();
        let mut spawned = 0;

        let result = ThreadPoolBuilder::new()
            .num_threads(3)
            .use_current_thread()
            .start_handler(move |index| {
                if index == 1 {
                    started_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv().unwrap();
                }
            })
            .spawn_handler(|builder| {
                spawned += 1;
                if spawned == 1 {
                    let handle = thread::Builder::new().spawn(|| builder.run())?;
                    handles.lock().unwrap().push(handle);
                    return Ok(());
                }

                // Worker 0 is already current, so this FIFO job is queued through
                // `WorkerThread.fifo` and may be stolen by worker 1 after `build()` fails.
                let fifo_tx = fifo_tx.clone();
                rayon_core::spawn_fifo(move || fifo_tx.send(()).unwrap());
                Err(Error::from(ErrorKind::WouldBlock))
            })
            .build();
        assert!(result.is_err());
        assert_eq!(rayon_core::current_thread_index(), None);

        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("worker 1 should reach start_handler");
        release_tx.send(()).unwrap();
        fifo_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("FIFO job should remain valid after a failed build");
        join_spawned(&handles);
    })
    .join()
    .unwrap();
}

#[test]
#[cfg_attr(any(target_os = "emscripten", target_family = "wasm"), ignore)]
#[cfg_attr(not(panic = "unwind"), ignore)]
fn use_current_thread_panicking_build_cleans_up() {
    thread::spawn(|| {
        let handles = Mutex::new(Vec::new());
        let mut spawned = 0;
        let result = catch_unwind(AssertUnwindSafe(|| {
            ThreadPoolBuilder::new()
                .num_threads(3)
                .use_current_thread()
                .spawn_handler(|builder| {
                    spawned += 1;
                    if spawned == 2 {
                        panic!("spawn_handler panic");
                    }
                    let handle = thread::Builder::new().spawn(|| builder.run())?;
                    handles.lock().unwrap().push(handle);
                    Ok(())
                })
                .build()
        }));
        assert!(result.is_err());
        join_spawned(&handles);

        assert_global_pool_works();
        assert_use_current_thread_build_succeeds();
    })
    .join()
    .unwrap();
}
