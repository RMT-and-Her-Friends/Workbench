// Build a single offline Windows kit from the explicit host and plugin archives.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {execFileSync} from 'node:child_process'
import {existsSync,readFileSync,readdirSync,writeFileSync,copyFileSync} from 'node:fs'
import path from 'node:path'
const input=path.resolve(process.argv[2])
const meta=JSON.parse(readFileSync(path.join(input,'rmt-version.json')))
const signed=process.argv.includes('--signed')
assert(meta.local&&!meta.draft&&!meta.test&&meta.arch==='x64')
const out=path.resolve(process.argv[3]||'dist/RMT-Workbench-'+meta.version+'-local-x64')
const zip=out+'.zip'
assert(!existsSync(zip)&&!existsSync(out)&&!existsSync(out+'.data'),'Choose a new destination')
const host=path.join(input,'rmt-workbench-'+meta.version+'-windows-x64.zip')
execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-Command',
  '[IO.Compression.ZipFile]::ExtractToDirectory($env:RMT_KIT_HOST,$env:RMT_KIT_OUT)'],
  {env:{...process.env,RMT_KIT_HOST:host,RMT_KIT_OUT:out},windowsHide:true})
assert.deepEqual(JSON.parse(readFileSync(path.join(out,'rmt-version.json'))),meta)
const extras=path.join(out,'plugins')
const names={'rmt-reader':'AI 轻浏览器','rmt-spreadsheet':'表格读写','rmt-browser':'浏览器自动化','text-utils':'离线文本工具'}
const list=[]
const hash=file=>createHash('sha256').update(readFileSync(file)).digest('hex')
for(const [id,title] of Object.entries(names)){
  const extension=signed&&id!=='text-utils'?'.rmtplugin':'.zip'
  const files=readdirSync(path.join(input,'plugins')).filter(s=>s.startsWith(id+'-')&&s.endsWith('-windows-x64'+extension))
  assert.equal(files.length,1)
  const file=path.join(extras,files[0])
  copyFileSync(path.join(input,'plugins',files[0]),file)
  list.push(title+'    '+files[0]+'\r\nSHA-256    '+hash(file))
}
writeFileSync(path.join(out,'rmt-portable.txt'),[
  '若梦兔工作台 '+meta.version+' · Windows x64 本地版',
  '',
  '完整解压到新的可写目录，双击 rmt-workbench.exe。请保留同目录的所有文件和此说明。',
  '需要 Microsoft Edge WebView2 运行时。启动工作台无需 GitHub、Node.js 或本地服务器。',
  '本地版默认关闭启动更新检查。本次未发布在线清单，请从本地安装可选插件。',
  '数据保存在程序文件夹旁边的同名 .data 文件夹。移动工作台时请一起移动，并保持名称对应。',
  '',
  '安装可选插件',
  '打开左下角「插件」，点「从本地安装」，选择 plugins 目录中下方列出的安装包，无需再次解压。',
  signed?'三个官方可选插件为已签名的 .rmtplugin 包。离线文本工具是社区示例 ZIP，请核对来源后按需信任并启用。':
    '本地包未使用发布私钥签名。请核对来源及下面的 SHA-256，确认后按需信任并启用。',
  '浏览器自动化和离线文本工具需要 Node.js 22 或更高版本，浏览器自动化另需可用浏览器。',
  '',...list
].join('\r\n')+'\r\n')
const files=readdirSync(out,{recursive:true,withFileTypes:true}).filter(e=>e.isFile()).map(e=>{
  const file=path.join(e.parentPath,e.name)
  const name=path.relative(out,file).replaceAll('\\','/')
  assert(!/\.(pem|cmd|pdb|key|ps1)$/i.test(name))
  return {name,file,sha256:hash(file)}
})
execFileSync('pwsh.exe',['-NoProfile','-NonInteractive','-File',path.resolve('tools/build/package-host.ps1')],{
  windowsHide:true,input:Buffer.from(JSON.stringify({zip,files})).toString('base64')})
writeFileSync(zip+'.sha256',hash(zip)+'  '+path.basename(zip)+'\n',{flag:'wx'})
console.log(zip,files.length,'files',hash(zip))
