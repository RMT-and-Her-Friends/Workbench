// Build from real, physically reduced sources. Never edit the input workspace,
// run the user's installed applications or create a second Cargo target tree.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {cpSync,existsSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync} from 'node:fs'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

const root=fileURLToPath(new URL('../',import.meta.url))
const target=path.resolve(root,process.env.CARGO_TARGET_DIR||'target')
const temp=path.join(root,'target')
mkdirSync(temp,{recursive:true})
const cwd=mkdtempSync(path.join(temp,'independent-host-'))
const env={...process.env,CARGO_TARGET_DIR:target}
delete env.RMT_DISTRIBUTION_MANIFEST
const cargo=(...args)=>execFileSync(env.CARGO||'cargo',args,{
  cwd,env,encoding:'utf8',windowsHide:true,stdio:['ignore','pipe','inherit']
})
const read=(base,file)=>readFileSync(path.join(base,file),'utf8')
// 只复制宿主直接或间接需要的平台库。新增业务包不能随通配符自动进入精简工作区。
const platform=new Set(['local-path','window','server'])
const removed=readdirSync(path.join(root,'packs'),{withFileTypes:true})
  .filter(entry=>entry.isDirectory()&&entry.name!=='examples'&&!platform.has(entry.name)).map(entry=>entry.name)
const omitted=['sdk/native','crates/tool-executor','ui/kit','packs/services.json','packs/frontend.json','packs/bundled.json',...removed.map(name=>'packs/'+name)]
// Cargo prunes unused packages from a partial workspace. The selection must
// never add a dependency, change its source, update its version or checksum.
function identities(text){
  return new Set(text.split('[[package]]').slice(1).map(section=>
    section.split(/\r?\n/).filter(line=>/^(name|version|source|checksum) = /.test(line)).join('\n')))
}

try{
  const paths=['Cargo.toml','Cargo.lock','build.rs','src','crates','sdk','migrations',
    'packs/examples/service-client','packs/examples/service-provider','conformance/fixtures']
  for(const name of platform)paths.push('packs/'+name)
  for(const file of paths)cpSync(path.join(root,file),path.join(cwd,file),{
    recursive:true,filter:file=>!['target','node_modules','.git'].includes(path.basename(file))&&
      !omitted.includes(path.relative(root,file).split(path.sep).join('/'))
  })
  for(const file of omitted)assert.ok(!existsSync(path.join(cwd,file)),file)
  const args=['--offline','-p','rmt-workbench']
  const graph=cargo('tree',...args,'--edges','normal,build,dev','--prefix','none')
  // packs/workbench 是外壳源码目录，rmt-workbench 是被测宿主自身。
  for(const id of [...removed.filter(name=>name!=='workbench'),'service-sdk','tool-executor'])assert.ok(!graph.includes('rmt-'+id+' '),id)
  const original=identities(read(root,'Cargo.lock'))
  for(const id of identities(read(cwd,'Cargo.lock')))assert.ok(original.has(id),id)
  assert.equal(read(cwd,'Cargo.toml'),read(root,'Cargo.toml'))
  // 共享缓存可能保留完整仓库编译的策略库。用本次临时目录的唯一标记单独编译，确认所有嵌入文件都在副本内。
  cargo('rustc','--offline','--locked','-p','rmt-tool-contract','--lib','--','--cfg',
    'independent_host="'+path.basename(cwd)+'"')
  cargo('build',...args,'--locked','--bins')
  const test='host::headless::'
  const output=cargo('test',...args,'--locked','--bin','rmt-workbench','--',test,'--test-threads=1')
  process.stdout.write(output)
  assert.match(output,/test result: ok\. \d+ passed; 0 failed/)
  for(const scenario of ['starts_and_settles_one_run_without_a_window','portable_provider_computes_and_isolates_consecutive_calls',
    'providers::separate_clients_keep_their_selected_process_through_refresh_disable_and_restart',
    'providers::same_contract_cannot_share_recovery_tickets_or_unconfirmed_writes',
    'providers::changing_either_installation_requires_a_new_choice',
    'providers::channels::independent_registrations_use_one_process_and_keep_separate_method_grants',
    'providers::channels::one_rejected_registration_does_not_close_the_other_channel',
    'providers::channels::a_stalled_registration_cannot_hold_a_ready_sibling_or_consume_its_request',
    'providers::channels::denied_capability_never_activates_or_inherits_a_tool_source_after_restart',
    'providers::channels::stopping_one_task_is_local_but_process_loss_interrupts_every_channel',
    'providers::channels::recovery_reserves_and_restarts_the_process_only_after_all_channels_are_idle',
    'providers::channels::delayed_ledger_admission_invalidates_the_other_channels_review_before_shutdown',
    'admission::admitted_service_reconciles_a_lost_receipt_without_starting_a_second_task',
    'admission::unresponsive_view_cannot_block_registration_or_consume_an_interruption',
    'admission::unconfirmed_project_registration_cannot_create_output_or_start_a_command',
    'admission::a_registration_that_never_reached_the_host_does_not_start_work',
    'delegation::verified_delegation_executes_only_the_reviewed_action_and_delivers_only_the_artifact',
    'delegation::two_authorized_callers_on_one_connection_keep_separate_results_and_cancellation',
    'delegation::revocation_during_handshake_prevents_delivery_of_the_reviewed_input_itself',
    'storage::independent_provider_writes_only_to_its_assigned_store_and_exchange',
    'storage::no_storage_is_advertised_without_permission',
    'rejected_handshake_never_sends_a_business_request_or_raw_stderr','blocked_first_write_obeys_the_handshake_deadline'])
    assert.ok(output.includes(test+scenario+' ... ok'),scenario)
  console.log('PASS 独立宿主与更新器、示例服务、多提供方、任务回执和逐次委托。未复制 '+omitted.join('、'))
}finally{
  rmSync(cwd,{recursive:true,force:true})
}
