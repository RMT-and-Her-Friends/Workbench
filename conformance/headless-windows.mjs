// 在没有插件目录的宿主中，通过同一条标准输入连接完成多次查询。
import assert from 'node:assert/strict'
import {spawnSync} from 'node:child_process'
import {copyFileSync,existsSync,mkdirSync,mkdtempSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const root=mkdtempSync(path.join(os.tmpdir(),'rmt-no-ui-'))
const home=path.join(root,'home')
mkdirSync(home)
const source=path.dirname(process.env.RMT_WORKBENCH_EXE)
for(const file of ['rmt-workbench.exe','vcruntime140.dll','vcruntime140_1.dll']){
  if(existsSync(path.join(source,file)))copyFileSync(path.join(source,file),path.join(root,file))
}
const commands=['host.status','plugins.list','tasks.snapshot','host.exit']
const input=commands.map((method,id)=>JSON.stringify({id,method})).join('\n')+'\n'
const run=spawnSync(path.join(root,'rmt-workbench.exe'),['--headless'],{
  cwd:root,input,encoding:'utf8',timeout:12000,windowsHide:true,env:{...process.env,RMT_WORKBENCH_HOME:home}
})
if(run.error)throw run.error
assert.equal(run.status,0,run.stderr)
const results=run.stdout.trim().split(/\r?\n/).map(line=>JSON.parse(line))
assert.deepEqual(results.map(r=>r.id),[0,1,2,3])
assert.equal(results[0].result.mode,'headless')
assert.deepEqual(results[1].result,[])
assert.deepEqual(results[2].result.active,[])
assert.equal(results[3].result.exiting,true)
assert.equal(existsSync(path.join(home,'webview')),false)
console.log('无界面宿主在缺少业务包和外壳时完成状态、插件、任务查询与退出')
