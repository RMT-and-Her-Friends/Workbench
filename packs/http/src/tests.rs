use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
};

fn fixture(
    f: impl FnOnce(TcpStream, String, Vec<u8>) + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/test?q=secret", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("no loopback client: {e}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
        }
        let len = headers
            .lines()
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
            .map_or(0, |(_, v)| v.trim().parse().unwrap());
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        f(socket, headers, body);
    });
    (url, handle)
}

fn call(args: Value) -> Result<Value, ToolError> {
    execute("http_request", &args.to_string(), &AtomicBool::new(false))
}

#[test]
fn methods_headers_utf8_and_non_success_statuses() {
    for method in METHODS {
        let body = if matches!(method, "POST" | "PUT" | "PATCH") {
            "发送"
        } else {
            ""
        };
        let reply = if method == "HEAD" { "" } else { "回复" };
        let (url, server) = fixture(move |mut socket, headers, content| {
            assert!(headers.starts_with(&format!("{method} /test?q=secret HTTP/1.1\r\n")));
            assert!(headers.to_lowercase().contains("\r\nx-test: ok\r\n"));
            assert!(!headers.to_lowercase().contains("authorization:"));
            assert!(!headers.to_lowercase().contains("cookie:"));
            assert_eq!(content, body.as_bytes());
            write!(
                socket,
                "HTTP/1.1 422 Error\r\nContent-Length: 6\r\n\r\n{reply}"
            )
            .unwrap();
        });
        let result =
            call(json!({"url":url,"method":method,"headers":{"X-Test":"ok"},"body":body})).unwrap();
        server.join().unwrap();
        assert_eq!(
            result,
            json!({"ok":false,"status":422,"body":reply,"bytes":reply.len()})
        );
    }
}

#[test]
fn never_follows_redirects() {
    let (url, server) = fixture(|mut socket, _, _| {
        write!(
            socket,
            "HTTP/1.1 302 Found\r\nLocation: /private\r\nContent-Length: 3\r\n\r\nabc"
        )
        .unwrap();
    });
    let result = call(json!({"url":url})).unwrap();
    server.join().unwrap();
    assert_eq!(
        result,
        json!({"ok":false,"status":302,"body":"abc","bytes":3})
    );
}

#[test]
fn rejects_invalid_input_before_network_access() {
    for bad in [
        "http://user:secret@localhost/",
        "file:///test",
        "http://localhost/#secret",
        "http://0x7f000001/",
        "http://localhost\\@host",
        "http://localhost:0",
        "https:///host",
    ] {
        assert_eq!(address(bad).unwrap_err(), BAD_URL);
    }
    for valid in [
        "https://example.org:443/?q=内容",
        "http://[::1]/",
        "http://[::1]:8080",
    ] {
        assert!(address(valid).is_ok());
    }
    for mut args in [
        json!({"method":"CONNECT"}),
        json!({"body":"text"}),
        json!({"timeout_ms":99}),
        json!({"timeout_ms":20001}),
        json!({"method":"POST","body":"测".repeat(BODY_LIMIT/3+1)}),
        json!({"headers":{"Host":"other"}}),
        json!({"headers":{"cONtent-length":"42"}}),
        json!({"headers":{"proxy-authorization":"secret"}}),
        json!({"headers":{"x":"secret\r\nbad"}}),
        json!({"headers":{"X":"secret","x":"secret"}}),
        json!({"headers":{"x":"a".repeat(HEADERS_LIMIT)}}),
    ] {
        args["url"] = json!("http://127.0.0.1/?secret");
        let err = prepare(&args.to_string()).unwrap_err();
        assert!(!err.contains("secret"));
    }
}

#[test]
fn response_limit_and_strict_utf8() {
    for content in [
        vec![b'a'; BODY_LIMIT],
        vec![b'a'; BODY_LIMIT + 1],
        vec![0xff],
    ] {
        let len = content.len();
        let (url, server) = fixture(move |mut socket, _, _| {
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n").unwrap();
            let _ = socket.write_all(&content);
        });
        let result = call(json!({"url":url}));
        server.join().unwrap();
        if len == BODY_LIMIT {
            let value = result.unwrap();
            assert_eq!(value["ok"], true);
            assert_eq!(value["bytes"], BODY_LIMIT);
        } else {
            let ToolError::Failure(error) = result.unwrap_err() else {
                panic!("unexpected timeout")
            };
            assert!(error.contains(if len == 1 { "UTF-8" } else { "64 KiB" }));
        }
    }
}

#[test]
fn stop_or_deadline_interrupts_blocked_header_and_body_reads() {
    for stop in [true, false] {
        for body in [true, false] {
            let flag = std::sync::Arc::new(AtomicBool::new(false));
            let signal = flag.clone();
            let (url, server) = fixture(move |mut socket, _, _| {
                if body {
                    write!(
                        socket,
                        "HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\npartial"
                    )
                    .unwrap();
                }
                signal.store(stop, Ordering::Release);
                let read = socket.read(&mut [0]);
                assert!(
                    matches!(read, Ok(0))
                        || read.is_err_and(|e| matches!(
                            e.kind(),
                            std::io::ErrorKind::ConnectionAborted
                                | std::io::ErrorKind::ConnectionReset
                        ))
                );
            });
            let args = json!({"url":url,"timeout_ms":if stop {10000} else {250}});
            let error = execute("http_request", &args.to_string(), &flag).unwrap_err();
            server.join().unwrap();
            assert_eq!(
                error,
                if stop {
                    CANCELLED.into()
                } else {
                    ToolError::Timeout(TIMEOUT.into())
                }
            );
        }
    }
}
