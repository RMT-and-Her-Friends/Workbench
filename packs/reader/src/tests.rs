use super::*;
use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    net::TcpListener,
    thread,
    time::Duration,
};

fn call(pages: &History, name: &str, args: Value) -> Result<Value, ToolError> {
    run(pages, name, &args.to_string(), &AtomicBool::new(false))
}

// Keep listening until the tool returns, so a redirect or a retry is observable.
fn open(pages: &History, headers: &str, body: &[u8]) -> Result<Value, ToolError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!(
        "http://{}/dir/page?q=1#local",
        listener.local_addr().unwrap()
    );
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| {
            let mut requests = 0;
            loop {
                let mut socket = match listener.accept() {
                    Ok((socket, _)) => socket,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        if done.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                requests += 1;
                assert_eq!(requests, 1);
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&socket);
                let mut request = String::new();
                while !request.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut request).unwrap(), 0);
                }
                assert!(request.starts_with("GET /dir/page?q=1 HTTP/1.1\r\n"));
                let lower = request.to_ascii_lowercase();
                assert!(!lower.contains("authorization:"));
                assert!(!lower.contains("cookie:"));
                write!(
                    socket,
                    "HTTP/1.1 {headers}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                let _ = socket.write_all(body);
            }
            assert_eq!(requests, 1);
        });
        let result = call(pages, "reader_open", json!({"url":url}));
        done.store(true, Ordering::Release);
        server.join().unwrap();
        result
    })
}

const PLAIN: &str = "200 OK\r\nContent-Type: text/plain; charset=utf-8";

#[test]
fn requires_explicit_http_url_without_credentials() {
    for raw in [
        "https://user:pass@example.org/",
        "https://user@example.org/",
        "https://@example.org/",
        "http://0x7f000001/",
        "http://localhost:0/",
        "http://localhost\\@example.org/",
        "file:///test",
        "https:///example.org",
    ] {
        assert_eq!(web_url(raw), Err(BAD_URL));
    }
    for raw in ["http://[::1]:8080/", "https://example.org/中文?q=a@b"] {
        assert!(web_url(raw).is_ok());
    }
    let pages = History::default();
    assert!(
        call(
            &pages,
            "reader_open",
            json!({"url":"http://localhost/", "headers":{"Cookie":"abc"}})
        )
        .is_err()
    );
    assert!(run(&pages, "reader_open", "{}", &AtomicBool::new(true)).is_err());
    assert!(pages.lock().unwrap().is_empty());
}

#[test]
fn redirects_are_only_links() {
    let pages = History::default();
    let page = open(&pages, "302 Found\r\nLocation: ../next", b"ignored").unwrap();
    assert_eq!(page["status"], 302);
    assert_eq!(page["links"][0]["id"], 1);
    assert_eq!(
        page["links"][0]["url"],
        Url::parse(page["url"].as_str().unwrap())
            .unwrap()
            .join("/next")
            .unwrap()
            .as_str()
    );
    assert!(!page["text"].as_str().unwrap().contains("ignored"));
    assert!(
        open(
            &pages,
            "307 Redirect\r\nLocation: https://user:pass@example.org",
            b""
        )
        .is_err()
    );
    assert_eq!(pages.lock().unwrap().len(), 1);
}

#[test]
fn cached_text_and_links_page_independently_by_unicode_character() {
    let pages = History::default();
    let mut html = format!("<title>示例</title>{}🐇目标", "字".repeat(3000));
    for n in 1..=13 {
        html.push_str(&format!("<a href='/{n}'>链接</a>"));
    }
    let page = open(
        &pages,
        "404 Not Found\r\nContent-Type: text/html",
        html.as_bytes(),
    )
    .unwrap();
    assert_eq!(page["title"], "示例");
    assert_eq!(page["status"], 404);
    assert_eq!(page["text"], "字".repeat(3000));
    assert_eq!(page["next_offset"], 3000);
    assert_eq!(page["next_link_offset"], 12);
    assert_eq!(page["links"].as_array().unwrap().len(), 12);
    let id = &page["page_id"];
    let read = |mut args: Value| {
        args["page_id"] = id.clone();
        call(&pages, "reader_read", args)
    };
    let next = read(json!({"offset":3000,"link_offset":12})).unwrap();
    assert!(next["text"].as_str().unwrap().starts_with("🐇目标链接[1]"));
    assert_eq!(next["links"][0]["id"], 13);
    assert_eq!(next["next_offset"], -1);
    assert_eq!(next["next_link_offset"], -1);
    let hit = read(json!({"query":"目标"})).unwrap();
    assert_eq!(hit["found"], true);
    assert_eq!(hit["offset"], 3001 - 256);
    assert!(hit["text"].as_str().unwrap().contains("🐇目标"));
    let miss = read(json!({"query":"目标","offset":3002})).unwrap();
    assert_eq!(miss["found"], false);
    assert_eq!(miss["text"], "");
    for args in [
        json!({"offset":64000}),
        json!({"link_offset":14}),
        json!({"query":" "}),
        json!({"query":"字".repeat(129)}),
    ] {
        assert!(read(args).is_err());
    }
}

#[test]
fn only_last_four_opens_survive_within_one_session() {
    let pages = History::default();
    let ids: Vec<_> = (0..5)
        .map(|i| {
            let page = open(&pages, PLAIN, format!("文{i}").as_bytes()).unwrap();
            page["page_id"].clone()
        })
        .collect();
    assert_eq!(pages.lock().unwrap().len(), 4);
    let read = |session: &History, id: &Value| call(session, "reader_read", json!({"page_id":id}));
    assert!(read(&pages, &ids[0]).is_err());
    assert!(read(&History::default(), &ids[4]).is_err());
    for (i, id) in ids.iter().enumerate().skip(1) {
        assert_eq!(read(&pages, id).unwrap()["text"], format!("文{i}"));
    }
}

#[test]
fn response_size_and_encoding_are_bounded_before_caching() {
    let pages = History::default();
    let page = open(&pages, PLAIN, &vec![b'a'; 1024 * 1024]).unwrap();
    assert_eq!(page["truncated"], true);
    let end = call(
        &pages,
        "reader_read",
        json!({"page_id":page["page_id"],"offset":65535}),
    )
    .unwrap();
    assert_eq!(end["text"], "a");
    for (header, body, expected) in [
        (PLAIN, vec![b'a'; 1024 * 1024 + 1], "1 MiB"),
        (PLAIN, vec![0xff], "UTF-8"),
        ("200 OK\r\nContent-Type: image/png", vec![0], "HTML"),
    ] {
        let ToolError::Failure(message) = open(&pages, header, &body).unwrap_err() else {
            panic!("unexpected timeout")
        };
        assert!(message.contains(expected), "{message}");
    }
    assert_eq!(pages.lock().unwrap().len(), 1);
}
