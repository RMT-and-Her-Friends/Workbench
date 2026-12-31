// Use the same public example and SDK allowlist for both desktop suites.
// Only the temporary upgrade changes the display text, not the tool contract.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {copyFile,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import path from 'node:path'
import {root} from './windows.mjs'

export const original='批量整理演示',updated='批量整理演示 · 独立新版'

export async function taskDemoArchives(base,{upgrade=false}={}){
  const staging=await mkdtemp(path.join(base,'task-package-'))
  try{
    const sources={
      'plugin.json':'packs/examples/task-demo/plugin.json',
      'mcp.json':'packs/examples/task-demo/mcp.json',
      'server.mjs':'packs/examples/task-demo/server.mjs',
      'tasks.mjs':'sdk/tasks.mjs',
      'plugin.mjs':'sdk/plugin.mjs',
      LICENSE:'LICENSE','LICENSE-example':'packs/examples/LICENSE',
    }
    for(const [file,source] of Object.entries(sources))
      await copyFile(path.join(root,source),path.join(staging,file))
    const doc=path.join(staging,'plugin.json'),entry=path.join(staging,'server.mjs')
    const first=JSON.parse(await readFile(doc,'utf8'))
    assert.equal(first.name,'task-demo')
    assert.equal(first.version,'1.0.0')
    const archive=version=>{
      const file=path.join(base,'task-demo-'+version+'.zip')
      execFileSync(path.join(process.env.SystemRoot,'System32','tar.exe'),
        ['-a','-cf',file,'--',...Object.keys(sources)],{cwd:staging,windowsHide:true})
      return {file,version}
    }
    const old=archive(first.version)
    if(!upgrade)return [old]
    const code=await readFile(entry,'utf8')
    assert.ok(code.includes(original))
    await writeFile(entry,code.replace(original,updated))
    await writeFile(doc,JSON.stringify({...first,version:'1.1.0'}))
    return [old,archive('1.1.0')]
  }finally{
    await rm(staging,{recursive:true})
  }
}
