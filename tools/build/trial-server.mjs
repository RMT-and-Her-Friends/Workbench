// Copied into the standalone test kit. Serve only signed release assets.
import {createServer} from 'node:http'
import {spawn} from 'node:child_process'
import {createReadStream,existsSync,readFileSync,writeFileSync,realpathSync,statSync} from 'node:fs'
import {fileURLToPath} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
const root=fileURLToPath(new URL('.',import.meta.url))
const bin=path.join(root,'app'),site=realpathSync(path.join(root,'releases'))
const meta=JSON.parse(readFileSync(path.join(bin,'rmt-version.json')))
assert.equal(meta.test,true)
const allowed=new Set()
for(const scope of ['workbench','plugins','frontend']){
  for(const channel of ['stable','beta']){
    const file='rmt-'+scope+'-'+channel+'/index.json'
    const index=JSON.parse(JSON.parse(readFileSync(path.join(site,file))).payload)
    assert.equal(index.test,true)
    allowed.add(file)
    for(const item of index.items)allowed.add(item.path)
  }
}
const app=createServer((req,res)=>{
  const url=req.url
  const item=url.split('/').slice(3).join('/')
  if(req.method!=='GET'||!allowed.has(item)){res.writeHead(404).end();return}
  if(url==='/releases/download/'+item){
    res.writeHead(302,{Location:'/local/assets/'+item}).end()
    return
  }
  const file=path.resolve(site,item)
  if(url!=='/local/assets/'+item||!existsSync(file)||!realpathSync(file).startsWith(site+path.sep)){
    res.writeHead(404).end()
    return
  }
  res.writeHead(200,{'Content-Length':statSync(file).size,'Cache-Control':'no-store'})
  createReadStream(file).on('error',()=>res.destroy()).pipe(res)
})
app.listen(0,'127.0.0.1',()=>{
  const address='http://127.0.0.1:'+app.address().port+'/releases/download/'
  writeFileSync(path.join(bin,'rmt-test-source.txt'),address)
  console.log('若梦兔工作台 · 隔离内测 '+meta.version+'\n'+address)
  console.log('请保留此窗口，升级后会自动重启工作台。完成后从托盘退出工作台，再关闭此窗口。')
  if(!process.argv.includes('--serve-only')){
    const env={...process.env,RMT_WORKBENCH_HOME:path.join(root,'trial-data')}
    delete env.WEBVIEW2_USER_DATA_FOLDER
    spawn(path.join(bin,'rmt-workbench.exe'),[],{cwd:bin,env,stdio:'inherit'})
  }
})
