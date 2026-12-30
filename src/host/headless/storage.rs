use super::*;

#[test]
fn independent_provider_writes_only_to_its_assigned_store_and_exchange() {
    run_with_service(
        r#"import {serve} from './service.mjs'
        import {writeFileSync} from 'node:fs'
        import {join} from 'node:path'
        await serve('echo',1,ctx=>ctx.register('say',({id})=>{
          if('root' in ctx||ctx.storage.version!==1)throw Error('invalid context')
          writeFileSync(join(ctx.storage.directory,'entry.txt'),id)
          writeFileSync(join(ctx.storage.exchange,'shared.txt'),'export')
          return {version:ctx.storage.version,identity:ctx.storage.id}
        }))"#,
        |plugin| {
            plugin["requires"]["capabilities"] = json!(["services.storage.v1"]);
            plugin["runtimeService"]["permissions"] = json!(["data.private", "data.exchange"]);
        },
        |hub, req, rx, _, home| {
            fs::write(home.0.join("entry.txt"), "unrelated").unwrap();
            hub.call(&req);
            let packet = loop {
                if let Output::Packet(packet) = rx.recv_timeout(LIMIT).unwrap() {
                    break packet;
                }
            };
            assert_eq!(packet["value"]["version"], 1, "{packet}");
            assert_eq!(packet["value"]["identity"].as_str().unwrap().len(), 64);
            let bucket = home.0.join("plugin-data/v1-example-service");
            let owner = fs::read_dir(bucket)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name();
            let private = home.0.join("plugin-data/v1-example-service").join(&owner);
            let exchange = home.0.join("plugin-files/v1-example-service").join(&owner);
            assert_eq!(
                fs::read(private.join("service/data/entry.txt")).unwrap(),
                b"headless-run"
            );
            assert_eq!(fs::read(exchange.join("shared.txt")).unwrap(), b"export");
            assert_eq!(fs::read(home.0.join("entry.txt")).unwrap(), b"unrelated");
            assert!(!home.0.join("shared.txt").exists());
        },
    )
}

#[test]
fn no_storage_is_advertised_without_permission() {
    run_with_directory(
        r#"import {serve} from './service.mjs'
        await serve('echo',1,ctx=>ctx.register('say',()=>({storage:!!ctx.storage,root:'root' in ctx})))"#,
        |hub, req, rx, _, home| {
            hub.call(&req);
            let Output::Packet(packet) = rx.recv_timeout(LIMIT).unwrap() else {
                panic!("unexpected task")
            };
            assert_eq!(
                packet["value"],
                json!({"storage":false,"root":false}),
                "{packet}"
            );
            assert!(!home.0.join("plugin-files").exists());
        },
    )
}
