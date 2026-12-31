// 两套回环升级场景共用测试源，所有签名和故障包都只写入临时目录。
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync,sign,createHash} from 'node:crypto'
import {createServer} from 'node:http'
import {once} from 'node:events'
import {cpSync,readFileSync,writeFileSync,readdirSync,existsSync,statSync,rmSync} from 'node:fs'
import path from 'node:path'
import {compareVersions} from '../../tools/check-release-versions.mjs'

export const tar=path.join(process.env.SystemRoot,'System32','tar.exe')
export const read=file=>JSON.parse(readFileSync(file))
export const put=(file,obj)=>writeFileSync(file,JSON.stringify(obj))
export const hash=b=>createHash('sha256').update(b).digest('hex')
export const run=(cmd,args,cwd)=>execFileSync(cmd,args,{cwd,windowsHide:true})

export function nextVersion(...versions){
  const latest=versions.reduce((a,b)=>compareVersions(a,b)>0?a:b)
  const [major,minor,patch]=latest.split(/[-+]/)[0].split('.')
  return [major,minor,BigInt(patch)+1n].join('.')
}

export function distributionSource({base,previous,candidate},after,{frontend}={}){
  const bin=previous.root,github=path.join(base,'github'),mirror=path.join(base,'mirror')
  const key=path.join(base,'ephemeral.pem')
  const {privateKey,publicKey}=generateKeyPairSync('ed25519')
  let mode='',redirects=0,requests=0
  function index(scope){return path.join(github,'rmt-'+scope+'-beta','index.json')}
  function patch(scope,update){
    const packet=read(index(scope))
    const doc=JSON.parse(packet.payload)
    update(doc.items)
    const payload=JSON.stringify(doc)
    put(index(scope),{payload,signature:sign(null,Buffer.from('RMTINDEX1\n'+payload),privateKey).toString('base64')})
  }
  const server=createServer((req,res)=>{
    requests++
    if(mode==='offline'){req.socket.destroy();return}
    if(mode==='retry'){mode='';res.writeHead(503);res.end();return}
    const url=req.url.split('?')[0]
    if(url.startsWith('/releases/download/')){
      redirects++
      res.writeHead(302,{Location:mode==='unsafe'?'http://localhost:1/blocked':url.replace('/releases/download/','/assets/')+'?token=fixture'})
      res.end()
      return
    }
    const root=url.startsWith('/assets/')?github:mirror
    const file=path.resolve(root,url.split('/').slice(2).join('/'))
    if(!file.startsWith(root+path.sep)||!existsSync(file)||!statSync(file).isFile()){res.writeHead(404);res.end();return}
    const data=readFileSync(file)
    if(mode==='badIndex'||mode==='badPackage')data[Math.floor(data.length/2)]^=1
    res.end(data)
  })
  async function start(){
    writeFileSync(key,privateKey.export({format:'pem',type:'pkcs8'}),{flag:'wx'})
    server.listen(0,'127.0.0.1')
    await once(server,'listening')
    const baseUrl='http://127.0.0.1:'+server.address().port
    writeFileSync(path.join(bin,'rmt-test-source.txt'),baseUrl+'/releases/download/')
    writeFileSync(path.join(bin,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
    for(const [layout,out,channel] of [['github',github,'beta'],['static',mirror,'stable']]){
      run(process.execPath,['tools/distribute.mjs','--input',after,'--out',out,'--key',key,'--layout',layout,'--channel',channel,'--test',
        ...(frontend?['--ui',frontend]:['--only','workbench'])])
    }
    return baseUrl
  }
  function close(){
    server.close()
    rmSync(key,{force:true})
  }

  function publishBrokenHost(){
    const {root:broken,version,meta:marker}=candidate
    const meta=path.join(broken,'rmt-version.json')
    const failedVersion=nextVersion(version)
    put(meta,{...read(meta),version:failedVersion})
    // 唯一故障为新标记与可执行文件的版本不符。沿用发行打包器，保留中文路径及文件摘要。
    const failed=path.join(base,'failed.zip')
    const expected=new Map(marker.distribution.files.map(f=>[f.path,f.sha256]))
    expected.set('rmt-version.json',hash(readFileSync(meta)))
    const files=readdirSync(broken,{recursive:true}).filter(f=>statSync(path.join(broken,f)).isFile()).map(f=>{
      const name=f.replaceAll('\\','/')
      assert.ok(expected.has(name),'发行清单外文件 '+name)
      return {name,file:path.join(broken,f),sha256:expected.get(name)}
    })
    assert.equal(files.length,expected.size)
    execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-File','tools/build/package-host.ps1'],{
      windowsHide:true,input:Buffer.from(JSON.stringify({zip:failed,files})).toString('base64')})
    const archive=readFileSync(failed)
    patch('workbench',([item])=>{
      writeFileSync(path.join(github,item.path),archive)
      Object.assign(item,{version:failedVersion,size:archive.length,sha256:hash(archive)})
    })
  }
  function checkBackup(oldHash){
    assert.ok(readdirSync(bin).filter(n=>n.startsWith('.rmt-update-')).some(n=>{
      const backup=path.join(bin,n,'backup/rmt-workbench.exe')
      return existsSync(backup)&&hash(readFileSync(backup))===oldHash
    }),'找不到本次升级前的宿主备份')
  }
  // 两个场景都由发行工具生成测试插件和索引，保留已有宿主与外壳目录。
  function publishPlugins(inputs){
    const out=path.join(base,'plugin-updates')
    run(process.execPath,['tools/distribute.mjs','--out',out,'--key',key,'--test','--only','plugins',
      ...inputs.flatMap(input=>['--input',input])])
    for(const name of readdirSync(out))cpSync(path.join(out,name),path.join(github,name),{recursive:true})
  }
  return {start,close,index,patch,publishPlugins,publishBrokenHost,checkBackup,
    set mode(value){mode=value},
    get requests(){return requests},
    get redirects(){return redirects}
  }
}
