// Assemble a portable offline test source and bootstrap. No private key in the kit.
import {execFileSync} from 'node:child_process'
import {generateKeyPairSync} from 'node:crypto'
import {copyFileSync,existsSync,readFileSync,mkdtempSync,writeFileSync,mkdirSync,rmSync,readdirSync,cpSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import assert from 'node:assert/strict'
import {compareVersions} from './check-release-versions.mjs'
import {upgradeRange} from './release/release-variants.mjs'
const [before,after,output]=process.argv.slice(2).map(v=>path.resolve(v))
const run=(cmd,args,cwd)=>execFileSync(cmd,args,{cwd,windowsHide:true,stdio:'inherit'})
const tar=path.join(process.env.SystemRoot,'System32','tar.exe')
const meta=dir=>JSON.parse(readFileSync(path.join(dir,'rmt-version.json')))
const old=meta(before),next=meta(after)
assert(old.test&&next.test&&old.distribution?.schema===1&&next.distribution?.schema===1,'需要两份带发行清单的测试包')
for(const pkg of [old,next])upgradeRange(pkg.version)
assert(compareVersions(next.version,old.version)>0,'目标宿主版本必须高于起始版本')
assert(!existsSync(output+'.zip'),'Use a new output name')
mkdirSync(output)
const app=path.join(output,'app'),site=path.join(output,'releases')
mkdirSync(app)
run(tar,['-xf',path.join(before,'rmt-workbench-'+old.version+'-windows-x64.zip'),'-C',app])
assert.deepEqual(meta(app),old,'起始 ZIP 与发行目录的版本信息不一致')
const tmp=mkdtempSync(path.join(os.tmpdir(),'rmt-test-key-'))
const key=path.join(tmp,'ephemeral.pem')
try{
  const {publicKey,privateKey}=generateKeyPairSync('ed25519')
  writeFileSync(key,privateKey.export({format:'pem',type:'pkcs8'}),{flag:'wx'})
  writeFileSync(path.join(app,'rmt-test.pub'),Buffer.from(publicKey.export({format:'jwk'}).x,'base64url').toString('base64'))
  for(const channel of ['beta','stable']){
    const out=channel==='beta'?site:path.join(tmp,'stable')
    run(process.execPath,['tools/distribute.mjs','--input',after,'--out',out,'--key',key,'--test',
      '--channel',channel,'--ui','9.0.0'])
    if(channel==='stable')for(const dir of readdirSync(out).filter(n=>n.endsWith('-stable')))cpSync(path.join(out,dir),path.join(site,dir),{recursive:true})
  }
}finally{rmSync(tmp,{recursive:true,force:true})}
copyFileSync('tools/build/trial-server.mjs',path.join(output,'trial-server.mjs'))
writeFileSync(path.join(output,'start.cmd'),'@echo off\r\ncd /d "%~dp0"\r\nnode trial-server.mjs\r\nif errorlevel 1 pause\r\n')
writeFileSync(path.join(output,'使用说明.txt'),[
  '若梦兔工作台 · Windows x64 隔离内测',
  '需要 Node.js 24 或更新版本和 WebView2。请完整解压到新的可写目录，双击 start.cmd。',
  '本机服务只监听 127.0.0.1，数据单独放在 trial-data。请保留命令行窗口，不要将 app 覆盖到日常安装。',
  '起点是含在线更新功能的 '+old.version+' 测试构建。点左下角「更新 → 检查更新 → 立即更新」，确认重启后得到 '+next.version+'。默认工作台插件 9.0.0 为独立测试版本。',
  '点「插件 → 发现插件」试用轻浏览器、表格、浏览器自动化或社区离线文本工具。请按需授权。',
  '完成后从托盘退出，再关闭服务窗口。下次仍用 start.cmd。若需重复整包升级，重新解压到另一个新目录。',
  '内测包只接受本机测试分发和本轮临时公钥。没有正式发布密钥，没有连接线上服务。'
].join('\r\n'))
run(tar,['-acf',output+'.zip','--options','zip:hdrcharset=UTF-8',...readdirSync(output)],output)
