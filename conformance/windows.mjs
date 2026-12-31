// Helpers shared by isolated Windows WebView2 tests.
import assert from 'node:assert/strict'
import { spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { createInterface } from 'node:readline'
import { existsSync, readFileSync } from 'node:fs'
import { mkdir, rename, writeFile } from 'node:fs/promises'
import path from 'node:path'
import os from 'node:os'
import { fileURLToPath } from 'node:url'
import { checkDesktopAvailable } from '../tools/windows-session.mjs'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
export async function reviewShot(app, name) {
  const dir = process.env.RMT_REVIEW_SHOTS
  if (!dir) return
  await mkdir(dir, { recursive: true })
  const { result } = await app.main.send('Page.captureScreenshot', { format: 'png' })
  await writeFile(path.join(dir, name + '.png'), Buffer.from(result.data, 'base64'))
}

if (process.platform !== 'win32') {
  console.log('SKIP: conformance E2E currently targets Windows only.')
  process.exit(0)
}
const exe = process.env.RMT_WORKBENCH_EXE || path.join(root, 'target', 'debug', 'rmt-workbench.exe')
// Only distribution-test binaries isolate the instance lease by profile.
// Normal builds still require the production desktop to be free.
const isolatedBuild=file=>readFileSync(file).includes('RMT-DISTRIBUTION-TEST-V1')
const testOnly=process.env.RMT_TEST_DISTRIBUTION==='1'&&isolatedBuild(exe)
const reviewPipe=testOnly&&readFileSync(exe).includes('RMT-ARCHITECTURE-REVIEW-V1')
if(process.env.RMT_ARCHITECTURE_DESKTOP&&!reviewPipe)
  throw Error('拒绝在独立测试桌面调用系统授权弹框')
const windowEndpoint=testOnly?undefined:checkDesktopAvailable()
if (!existsSync(exe)) throw new Error(`Missing ${exe}. Build Workbench first.`)

const sleep = ms => new Promise(resolve => setTimeout(resolve, ms))

// Fixture libraries are written before their external plugins are enabled.
// Review each requested step in the active macro using the real editor.
export async function reviewFixtureTools(main, steps) {
  for (const {id, rawName} of steps) {
    const card = `.mc-card[data-node-id="${id}"][data-action="${rawName}"]`
    const target = selector => `document.querySelector(${JSON.stringify(card + ' ' + selector)})`
    const toggle = target('[data-role=macro-expand]')
    const adopt = target('[data-role=macro-adopt-definition]')
    await main.wait(target('.mc-warning') + '?.textContent.includes("工具定义已变更")')
    await main.eval(`if (${toggle}.ariaExpanded !== 'true') ${toggle}.click()`)
    await main.wait(adopt + '?.getClientRects().length')
    await main.eval(adopt + '.click()')
    await main.wait(`!${adopt} && !${target('.mc-warning')}.textContent.includes("工具定义已变更")`)
  }
  await main.wait('document.querySelector("[data-role=macro-save]").textContent.includes("已保存")')
}

// A Windows decoder can briefly hold the previous frame open. Replace it
// atomically between polls so a reader never sees a half-written image.
export async function replaceTestFrame(frame, image) {
  const next = frame + '.tmp'
  await writeFile(next, image, 'base64')
  for (let attempt = 0; ; attempt++) {
    try {
      return await rename(next, frame)
    } catch (error) {
      if (attempt >= 20 || !['EPERM','EBUSY'].includes(error.code)) throw error
      await sleep(25)
    }
  }
}

async function getTargets(port) {
  try {
    return await (await fetch(`http://127.0.0.1:${port}/json`)).json()
  } catch {
    return []
  }
}
async function waitTarget(port, predicate, timeout = 15000) {
  const started = Date.now()
  while (Date.now() - started < timeout) {
    const target = (await getTargets(port)).find(predicate)
    if (target) return target
    await sleep(150)
  }
  throw new Error(`Timed out waiting for WebView2 target on ${port}`)
}

class Cdp {
  static async open(wsUrl) {
    const client = new Cdp(wsUrl)
    await client.connect()
    return client
  }
  constructor(wsUrl) {
    this.wsUrl = wsUrl
    this.serial = 0
    this.pending = new Map()
    this.contexts=new Map()
    this.closed = false
  }
  async connect() {
    this.ws = new WebSocket(this.wsUrl)
    await new Promise((resolve, reject) => {
      this.ws.onopen = resolve
      this.ws.onerror = () => reject(new Error('WebSocket connection failed'))
    })
    this.ws.onmessage = event => {
      const message = JSON.parse(event.data)
      if(message.method==='Runtime.executionContextCreated'&&!message.sessionId){
        const {auxData,id}=message.params.context
        if(auxData?.isDefault)this.contexts.set(auxData.frameId,id)
      }
      if(message.method==='Runtime.executionContextsCleared'&&!message.sessionId)this.contexts.clear()
      if (message.id === undefined) return
      const waiter = this.pending.get(message.id)
      if (waiter) {
        this.pending.delete(message.id)
        waiter(message)
      }
    }
    this.ws.onclose = () => {
      this.closed = true
      for (const waiter of this.pending.values()) waiter({ error: { message: 'connection closed' } })
      this.pending.clear()
    }
  }
  // Test each workspace in its own WebView2 execution target. No test
  // transport or same-origin exception is added to the production shell.
  async workspace(name,{select=true}={}){
    const selector=JSON.stringify('iframe[data-workspace="'+name+'"]')
    if(select)await this.eval('document.querySelector('+JSON.stringify('button[data-workspace="'+name+'"]')+').click();true')
    const response=await this.send('Runtime.evaluate',{expression:'document.querySelector('+selector+')'})
    const objectId=response.result.result.objectId
    if(!objectId)throw Error('Missing workspace '+name)
    const {result:{node}}=await this.send('DOM.describeNode',{objectId})
    await this.send('Runtime.releaseObject',{objectId})
    await this.send('Runtime.enable')
    const result=await until('workspace '+name,async()=>{
      if(this.contexts.has(node.frameId))return {contextId:this.contexts.get(node.frameId)}
      const packet=await this.send('Target.attachToTarget',{targetId:node.frameId,flatten:true})
      return packet.result
    },5000)
    const client=Object.create(this)
    client.send=(method,params)=>this.send(method,method==='Runtime.evaluate'&&result.contextId?{...params,contextId:result.contextId}:params,result.sessionId)
    client.eval=expression=>Cdp.prototype.eval.call(client,expression.replaceAll("import('./protocol.js')","import('https://modules.invalid/sdk/frame-api.js')"))
    return client
  }
  send(method, params = {},sessionId) {
    if (this.closed) return Promise.reject(new Error('CDP connection closed'))
    const id = ++this.serial
    const promise = new Promise(resolve => this.pending.set(id, resolve))
    this.ws.send(JSON.stringify({ id, method, params,sessionId }))
    return promise
  }
  async eval(expression) {
    const response = await this.send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
    if(response.error)throw Error(response.error.message)
    const details = response.result?.exceptionDetails
    if (details) {
      const message = details.exception?.description ?? details.text ?? 'evaluation failed'
      throw new Error(message)
    }
    return response.result?.result?.value
  }
  async wait(expression, { timeout = 15000, label = expression } = {}) {
    const started = Date.now()
    let last
    while (Date.now() - started < timeout) {
      try {
        last = await this.eval(expression)
        if (last) return last
      } catch (error) {
        last = error.message
      }
      await sleep(120)
    }
    throw new Error(`Timed out waiting for ${label}; last=${JSON.stringify(last)}`)
  }
  close() {
    try { this.ws?.close() } catch {}
    this.closed = true
  }
}

// Checking titles alone misses Windows Terminal tabs. A DETACHED_PROCESS
// process has no console to attach to, even when conhost would be hidden.
export function assertBackgroundServices(app, external = false) {
  const script=String.raw`
    $ErrorActionPreference='Stop'
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class McpConsoleCheck {
  [DllImport("kernel32.dll")] public static extern bool FreeConsole();
  [DllImport("kernel32.dll",SetLastError=true)] static extern bool AttachConsole(uint pid);
  public static int Probe(uint pid) {
    if (!AttachConsole(pid)) return Marshal.GetLastWin32Error();
    FreeConsole();
    return 0;
  }
}
'@
    $children=Get-CimInstance Win32_Process -Filter "ParentProcessId=$env:RMT_TEST_PID" |
      Where-Object { $_.Name -match '^(rmt-.+|node)\.exe$' }
    [void][McpConsoleCheck]::FreeConsole()
    foreach ($child in $children) {
      $result=[McpConsoleCheck]::Probe($child.ProcessId)
      if ($result -ne 6) {throw "$($child.Name) expected ERROR_INVALID_HANDLE (no console), got $result"}
      [Console]::WriteLine($child.Name)
    }
  `
  const result=spawnSync('powershell.exe',['-NoProfile','-NonInteractive','-Command',script],
    {env:{...process.env,RMT_TEST_PID:String(app.child.pid)},windowsHide:true,encoding:'utf8',timeout:12000})
  if (result.status!==0) throw result.error ?? new Error(result.stderr)
  const expected=['basic','data','conversation','files','terminal','desktop','input','vision','ocr','uia','http','interaction'].map(n=>'rmt-'+n+'.exe')
  expected.push('rmt-macro-service.exe','rmt-ai-service.exe')
  if (external) expected.push(path.basename(process.execPath))
  assert.deepEqual(result.stdout.trim().split(/\r?\n/).sort(),expected.sort())
  console.log('PASS '+expected.length+' background services running without consoles')
}

// The duplicate-launch tests must be able to pass an unused data path
// without this helper creating it before the desktop elects an owner.
function startProcess({ home, port, args = [], executable=exe }) {
  if(testOnly&&(!path.isAbsolute(home)||!isolatedBuild(executable)))throw Error('Expected a distribution-test executable and absolute profile')
  if(reviewPipe&&(!process.env.RMT_ARCHITECTURE_DESKTOP||process.env.RMT_REVIEW_FIXTURES!=='1'
    ||!path.resolve(home).startsWith(path.resolve(os.tmpdir())+path.sep)
    ||!readFileSync(executable).includes('RMT-ARCHITECTURE-REVIEW-V1')))
    throw Error('调试审批通道要求独立验收桌面、临时配置和对应的测试程序')
  const env = { ...process.env }
  for (const name of Object.keys(env)) if (/^(RMT_AI_|RMT_SERVICE_INPUT_|RMT_INPUT_|WEBVIEW2_USER_DATA_FOLDER$)/i.test(name)) delete env[name]
  const child = spawn(executable, args, {
    windowsHide:true,
    cwd: root,
    env: {
      ...env,
      RMT_WORKBENCH_HOME: home,
      // Applies only to the private test WebView. Native prompts are excluded
      // separately by the architecture-e2e build, before the window opens.
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}${reviewPipe?' --mute-audio':''}`,
    },
    stdio: [reviewPipe?'pipe':'ignore', 'pipe', 'pipe'],
  })
  const logs = { stdout: '', stderr: '' }
  if(!reviewPipe)child.stdout.on('data', chunk => { logs.stdout += chunk })
  child.stderr.on('data', chunk => { logs.stderr += chunk })
  const exit = new Promise(resolve => {
    child.once('error', error => {
      logs.stderr += error.message
      resolve({ code: null, signal: null })
    })
    child.once('exit', (code, signal) => resolve({ code, signal }))
  })
  return { child, logs, port, home, exit }
}

const packaged=name=>JSON.parse(readFileSync(path.join(root,'packs',name+'.json'),'utf8'))
const offeredPackages=new Set([
  ...packaged('bundled').map(p=>p.name),
  ...Object.keys(packaged('frontend')).filter(p=>p!=='rmt-workbench-ui'),
  ...packaged('services')
])
function reviewDecision(run,{kind,text}){
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='plugins'&&typeof text==='string'){
    if(kind==='enable'&&/\n插件　demo\n内容指纹　[a-f0-9]{64}\n/.test(text)){
      run.reviews.push({kind,text})
      return true
    }
    if(kind==='skills'){
      const exact=/^仅为本次请求交付以下技能内容？\n发起插件　rmt-chat（[a-f0-9]{64}）\n接收服务　rmt-ai-service · ai\.generate（[a-f0-9]{64}）\n(?:手选使用|允许自动选择)　\/demo:summarize　内容版本 [a-f0-9]{64}\n来源　demo（[a-f0-9]{64}）\n仅本次交付正文及列明的资料。接收服务可读取这些内容，涉及联网时请核对接收方。工具执行仍须单独授权。$/.test(text)
      run.reviews.push({kind,text})
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      return exact&&!deny
    }
  }
  if(kind==='erase'){
    if(!reviewPipe||process.env.RMT_TEST_SUITE!=='workspace-plugins')return false
    const exact=/^永久清除这一份插件私有资料？\n插件　plain-editor\n资料来源　已卸载\n资料归属　[a-f0-9]{64}\n当前安装指纹　未安装\n范围　1 个文件，共 [0-9]+ 字节\n操作　[a-f0-9]{64}\n/.test(text)
    const denied=run.denyReview===kind
    if(denied)delete run.denyReview
    run.reviews.push({kind,text})
    return exact&&!denied
  }
  if(kind==='execution'){
    const lines=String(text).replaceAll('\r\n','\n').trim().split('\n')
    const names=lines.slice(2,-2).map(line=>/^([a-z0-9-]+) [0-9]+\.[0-9]+\.[0-9]+ · [a-f0-9]{12} · .+$/.exec(line)?.[1])
    const valid=names.length>0&&names.length<=32&&lines[0]==='允许以下 '+names.length+' 个插件在本机运行？'&&
      names.length===new Set(names).size&&names.every(name=>offeredPackages.has(name))
    const denied=run.denyReview===kind
    if(denied)delete run.denyReview
    const approved=valid&&run.approveStartup&&!denied
    run.startupReviews.push({kind,text,names,approved})
    if(!valid)run.logs.stderr+='Unexpected installation review '+JSON.stringify(lines)+'\n'
    return approved
  }
  if(kind==='storage'){
    text=String(text).replaceAll('\r\n','\n')
    const permitted=process.env.RMT_TEST_SUITE==='upgrade-recovery'?['rmt-chat']:
      process.env.RMT_TEST_SUITE==='workspace-plugins'?['example-chat','plain-editor']:[]
    const target=/\n目标插件　([a-z-]+)\n目标内容指纹　[a-f0-9]{64}\n/.exec(text)?.[1]
    if(!reviewPipe||!permitted.includes(target))return false
    run.reviews.push({kind,text})
    const deny=run.denyReview===kind
    if(deny)delete run.denyReview
    return !deny
  }
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='macro-archive'&&kind==='prepared'&&typeof text==='string'){
    run.reviews.push({kind,text})
    const expected=run.expectedDraft
    delete run.expectedDraft
    const actual=text.replaceAll('\r\n','\n').replace(/内容指纹　[a-f0-9]{64}\n/,'')
    if(expected?.includes('在本机宏服务私有目录保存原始录制，直到手动删除')){
      return actual.replace(/\n草稿 [a-f0-9]{64} · [1-9]\d{0,3} 字节\n/,'\n草稿 <本次录制> · <长度> 字节\n')===expected
    }
    return !!expected&&actual===expected
  }
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='assist'&&typeof text==='string'&&['binding','prepared'].includes(kind)){
    text=text.replaceAll('\r\n','\n')
    run.reviews.push({kind,text})
    const deny=run.denyReview===kind
    if(deny)delete run.denyReview
    if(kind==='prepared'){
      return !deny&&/^确认本次操作？\n请求插件　rmt-macro\n服务　macro\.sendSuggestion\n服务插件　rmt-macro-service\n内容指纹　[a-f0-9]{64}\n仅向以下接收方发送本次核对的内容。可能产生模型费用，不会自动保存或执行建议。\n辅助插件　rmt-macro-adapter\n模型服务　rmt-model-service\n/.test(text)&&
        /\n地址　http:\/\/127\.0\.0\.1:\d+\/v1\n模型　sample\n(?:编辑辅助|录制整理|定位修复)　[^\n]+\n文字数据　\d+ 字节　截图　[01] 张\n\n如果没有主动核对本次请求，请选择取消。$/.test(text)
    }
    if(deny)return false
    return /\n消费方　rmt-model-settings　[a-f0-9]{64}\n服务　model v1\n契约　local\.rmt \/ rmt\.model\/v1\n原选择　未选择\n新选择　rmt-model-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　rmt-macro-adapter　[a-f0-9]{64}\n服务通道　macroAssistant\n权限　\["model.infer"\]\n方法　\["targets","generate","generationStatus"\]\n服务　model v1\n契约　local\.rmt \/ rmt\.model\/v1\n原选择　未选择\n新选择　rmt-model-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　rmt-macro-service　[a-f0-9]{64}\n服务通道　macro\n权限　\["macroAssistance.suggest"\]\n方法　\["advisors","suggest"\]\n服务　macroAssistant v1\n契约　local\.rmt \/ rmt\.macro-assistance\/v1\n原选择　未选择\n新选择　rmt-macro-adapter　[a-f0-9]{64}\n/.test(text)
  }
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='model-settings'&&kind==='enable'&&
    typeof text==='string'&&/\n插件　(?:analyst|reader)\n内容指纹　[a-f0-9]{64}\n/.test(text.replaceAll('\r\n','\n'))){
    run.reviews.push({kind,text})
    return true
  }
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='model-settings'&&kind==='binding'&&typeof text==='string'){
    text=text.replaceAll('\r\n','\n')
    const exact=/\n消费方　reader　[a-f0-9]{64}\n服务　conversation v1\n契约　local\.rmt \/ rmt\.conversation\/v1\n原选择　未选择\n新选择　rmt-conversation-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　rmt-conversation-service　[a-f0-9]{64}\n服务通道　conversation\n权限　\["model.infer"\]\n方法　\["targets","generate"\]\n服务　model v1\n契约　local\.rmt \/ rmt\.model\/v1\n原选择　未选择\n新选择　rmt-model-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　analyst　[a-f0-9]{64}\n服务　agent v1\n契约　local\.rmt \/ rmt\.agent\/v1\n原选择　未选择\n新选择　rmt-agent-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　rmt-agent-service　[a-f0-9]{64}\n服务通道　agent\n权限　\["model.infer"\]\n方法　\["targets","generate"\]\n服务　model v1\n契约　local\.rmt \/ rmt\.model\/v1\n原选择　未选择\n新选择　rmt-model-service　[a-f0-9]{64}\n/.test(text)||
      /\n消费方　(?:rmt-model-settings|probe)　[a-f0-9]{64}\n服务　model v1\n契约　local\.rmt \/ rmt\.model\/v1\n原选择　未选择\n新选择　rmt-model-service　[a-f0-9]{64}\n/.test(text)
    run.reviews.push({kind,text})
    const deny=run.denyReview===kind
    if(deny)delete run.denyReview
    return exact&&!deny
  }
  if(reviewPipe&&process.env.RMT_TEST_SUITE==='service-bindings'&&typeof text==='string'){
    text=text.replaceAll('\r\n','\n')
    if(kind==='prepared'){
      run.reviews.push({kind,text})
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      return !deny&&/^确认本次操作？\n请求插件　meter-left\n服务　meter\.publish\n服务插件　meter-north\n内容指纹　[a-f0-9]{64}\n发布所选读数\n测点 north\n读数 15\n\n如果没有主动核对本次请求，请选择取消。$/.test(text)
    }
    if(kind==='handover'&&text.includes('原工作区　meter-client-measure　')&&text.includes('接管工作区　meter-assistant　')&&
      text.includes('服务插件　meter-pair　')&&text.includes('服务　measure v1\n')&&text.includes('任务组　sample\n')){
      run.reviews.push({kind,text})
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      return !deny&&text.includes('契约　sample.lab / measure\n')&&text.includes('接管方法　take\n')
    }
    if(kind==='decision'&&text.includes('请求插件　meter-client-measure\n服务　measure.decide\n')&&
      text.includes('服务插件　meter-pair · measure v1\n')&&text.includes('契约　sample.lab / measure')){
      run.reviews.push({kind,text})
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      return !deny&&text.includes('范围　Record sample\n')
    }
    if((kind==='recovery'||kind==='termination')&&text.includes('插件　meter-pair\n')){
      run.reviews.push({kind,text})
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      const expected=kind==='termination'?
        text.startsWith('等待已超时。确认强制结束以下服务进程？\n')&&/服务　(measure|export)\n/.test(text):
        text.includes('服务　measure\n')
      return !deny&&expected&&text.includes('Sample export')&&text.includes('Sample measure')
    }
    if(kind==='enable'&&/插件　meter-(?:transfer|sender|screen)\n/.test(text)){
      run.reviews.push({kind,text})
      if(text.includes('插件　meter-screen\n'))return text.includes('确认正在持续显示任务状态')&&!text.includes('控制可见任务的暂停、继续和停止')
      if(text.includes('插件　meter-transfer\n'))return text.includes('提供服务　transfer v1 · example.lab / transfer')
      return text.includes('插件　meter-sender\n')
    }
    if(kind==='enable'&&/插件　meter-(?:relay|gauge)\n/.test(text)){
      run.reviews.push({kind,text})
      if(text.includes('插件　meter-relay\n'))return text.includes('提供服务　display v1 · sample.lab / dashboard\n申请能力　在原请求内调用单独绑定的服务\n')
      return text.includes('display.read')&&!text.includes('meter.read')
    }
    if(kind==='binding'||kind==='enable'&&/插件　meter-(?:north|south|east|other|left|right|pair|assistant|client-(?:measure|export))\n/.test(text)){
      run.reviews.push({kind,text})
      if(kind==='enable')return true
      const deny=run.denyReview===kind
      if(deny)delete run.denyReview
      if(/消费方　meter-gauge　[a-f0-9]{64}\n服务　display v1\n契约　sample.lab \/ dashboard\n/.test(text))
        return !deny&&/新选择　meter-relay　[a-f0-9]{64}\n/.test(text)
      if(/消费方　meter-relay　[a-f0-9]{64}\n服务通道　display\n权限　\["meter.read"\]\n方法　\["read"\]\n服务　meter v1\n契约　sample.lab \/ meter\n/.test(text))
        return !deny&&/新选择　meter-south　[a-f0-9]{64}\n/.test(text)
      if(/消费方　meter-sender　[a-f0-9]{64}\n服务　transfer v1\n契约　example.lab \/ transfer\n/.test(text))
        return !deny&&/新选择　meter-transfer　[a-f0-9]{64}\n/.test(text)
      if(/消费方　meter-assistant　[a-f0-9]{64}\n服务　measure v1\n契约　sample.lab \/ measure\n/.test(text))
        return !deny&&/新选择　meter-pair　[a-f0-9]{64}\n/.test(text)
      if(/消费方　meter-client-(measure|export)　[a-f0-9]{64}\n服务　\1 v[12]\n契约　sample.lab \/ \1\n/.test(text))
        return !deny&&/新选择　meter-pair　[a-f0-9]{64}\n/.test(text)
      return !deny&&/消费方　meter-(?:left|right)　[a-f0-9]{64}\n服务　meter v1\n契约　sample.lab \/ meter\n/.test(text)&&
        /新选择　(?:解除选择|meter-(?:north|south)　[a-f0-9]{64})\n/.test(text)
    }
  }
  if(!['enable','policy','import','permission','decision','recovery','delegation'].includes(kind)||typeof text!=='string')return false
  text=text.replaceAll('\r\n','\n')
  if(kind==='delegation'||kind==='enable'&&/插件　(?:writer|relay|client-a|client-b)\n/.test(text)){
    const suite=process.env.RMT_TEST_SUITE
    const writer=kind==='enable'&&text.includes('插件　writer\n')&&suite==='operation-evidence'
    if(!reviewPipe||(!writer&&suite!=='delegation'))return false
    run.reviews.push({kind,text})
    if(kind==='enable')return true
    const denied=run.denyReview===kind
    if(denied)delete run.denyReview
    return !denied&&text.includes('发起插件　client-a（')&&text.includes('服务　relay · relay.save（')&&
      text.includes('工具　writer · store/append（')&&text.includes('完整参数　{"text":"client-a"}\n仅交付　artifact\n')
  }
  const allow=kind==='recovery'?/服务　(?:guard|stall)\n/.test(text):kind!=='enable'||/插件　(?:rmt-[\w-]+|example-service|example-client|example-automation|example-guard|example-observer|example-scheduler|slow-list|example-model|example-chat|example-editor|plain-editor|alternative-workspace|build-test|task-demo|file-events|text-utils|plugin-studio|probe)\n/.test(text)
  const deny=run.denyReview===kind
  if(deny)delete run.denyReview
  run.reviews.push({kind,text})
  return !deny&&allow
}

// One pipe per temporary debug process. No native dialog, simulated button,
// keyboard event or OS notification is involved in this test path.
function fixtureStream(run){
  const prefix='RMT_TEST_REVIEW '
  run.child.stdin.on('error',error=>{if(!run.child.killed)run.logs.stderr+=error.message})
  createInterface({input:run.child.stdout}).on('line',line=>{
    if(!line.startsWith(prefix)){run.logs.stdout+=line+'\n';return}
    const data=JSON.parse(line.slice(prefix.length))
    if(!Number.isSafeInteger(data.id)||data.id<1||!run.child.stdin.writable)return
    run.child.stdin.write(JSON.stringify({id:data.id,approved:reviewDecision(run,data)})+'\n')
  })
}

// Only the explicitly requested distribution-test process with a disposable
// profile. Invoke its native button directly, never send global input.
function fixtureReviews(run){
  if(!run.child.pid)return
  const script=`
    $ErrorActionPreference='Stop'
    [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
    Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes
    $owner=[Diagnostics.Process]::GetProcessById([int]$env:RMT_TEST_PID)
    $null=$owner.Handle
    $element=[Windows.Automation.AutomationElement]
    $children=[Windows.Automation.TreeScope]::Children
    $root=$element::RootElement
    $filter=[Windows.Automation.AndCondition]::new(
      [Windows.Automation.PropertyCondition]::new($element::ProcessIdProperty,$owner.Id),
      [Windows.Automation.PropertyCondition]::new($element::ClassNameProperty,'#32770'))
    # Hidden/remote desktops may expose MessageBox controls as generic panes.
    $label=[Windows.Automation.PropertyCondition]::new($element::AutomationIdProperty,'65535')
    Add-Type -Namespace RmtTest -Name ReviewDialog -MemberDefinition @'
      [System.Runtime.InteropServices.DllImport("user32.dll")]
      public static extern IntPtr GetDlgItem(IntPtr parent, int id);
      [System.Runtime.InteropServices.DllImport("user32.dll")]
      public static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
      [System.Runtime.InteropServices.DllImport("user32.dll")]
      public static extern bool PostMessage(IntPtr window, uint message, IntPtr w, IntPtr l);
'@
    $kinds=@{'若梦兔 · 核对本次安装与执行范围'='execution';'若梦兔 · 启用插件'='enable';'若梦兔 · 保存授权'='policy';'若梦兔 · 信任并导入'='import';'若梦兔 · 确认信任'='permission';'若梦兔 · 确认授权'='decision'}
    while(!$owner.HasExited){
      Start-Sleep -Milliseconds 100
      try{
        $dialog=$root.FindFirst($children,$filter)
        if(!$dialog){continue}
        $kind=$kinds[$dialog.Current.Name]
        if(!$kind){continue}
        $text=($dialog.FindAll($children,$label) | ForEach-Object {$_.Current.Name}) -join [Environment]::NewLine
        if(!$text){continue}
        [Console]::WriteLine((ConvertTo-Json -Compress -InputObject @{kind=$kind;text=$text}))
        $action=[Console]::ReadLine()
        if(!$action -or $owner.HasExited){break}
        $id=if($action -eq 'approve'){'1'}else{'2'}
        $handle=[IntPtr]$dialog.Current.NativeWindowHandle
        $button=[RmtTest.ReviewDialog]::GetDlgItem($handle,[int]$id)
        [uint32]$ownerId=0
        $null=[RmtTest.ReviewDialog]::GetWindowThreadProcessId($button,[ref]$ownerId)
        if($button -ne [IntPtr]::Zero -and !$owner.HasExited -and $ownerId -eq $owner.Id){
          $null=[RmtTest.ReviewDialog]::PostMessage($button,0x00F5,[IntPtr]::Zero,[IntPtr]::Zero)
        }
      }catch [Windows.Automation.ElementNotAvailableException]{}
    }`
  const driver=spawn('powershell.exe',['-NoProfile','-NonInteractive','-Command',script],
    {windowsHide:true,env:{...process.env,RMT_TEST_PID:String(run.child.pid)}})
  run.exit.then(()=>driver.kill())
  driver.stderr.on('data',chunk=>{run.logs.stderr+=chunk})
  driver.stdin.on('error',error=>{if(!driver.killed)run.logs.stderr+=error.message})
  createInterface({input:driver.stdout}).on('line',line=>{
    if(run.child.exitCode!==null||run.child.killed)return
    driver.stdin.write(reviewDecision(run,JSON.parse(line))?'approve\n':'deny\n')
  })
}
async function launch({ home, port, readyTimeout = 20000, executable=exe, recovery=false, readySelector, approveStartup=true }) {
  await mkdir(home, { recursive: true })
  const run = startProcess({ home, port, executable })
  const { child, logs, exit } = run
  const reviewFixture=testOnly&&process.env.RMT_REVIEW_FIXTURES==='1'&&path.resolve(home).startsWith(path.resolve(os.tmpdir())+path.sep)
  run.reviews=[]
  run.startupReviews=[]
  run.approveStartup=reviewFixture&&approveStartup===true
  if(reviewPipe)fixtureStream(run)
  else if(reviewFixture)void fixtureReviews(run)
  let main
  try {
    const target = await waitTarget(port, item => item.type === 'page' && item.url.includes('rmt.localhost'))
    main = await Cdp.open(target.webSocketDebuggerUrl)
    await main.wait(readySelector?"document.documentElement.dataset.ready==='true' && !!document.querySelector("+JSON.stringify(readySelector)+")":recovery?"document.documentElement.dataset.ready==='true' && !!document.querySelector('#plugins')":`document.documentElement.dataset.ready === 'true' && !!document.querySelector('[data-role="updates"]')`,
      { timeout: readyTimeout, label: 'workbench shell ready' })
  } catch (error) {
    if(main&&!main.closed)logs.shell=await main.eval(
      `({ready:document.documentElement.dataset.ready,toast:document.querySelector('.toast')?.textContent,status:document.querySelector('#status')?.textContent,
        mounted:[...new Set([...document.querySelectorAll('[data-contribution]')].map(n=>n.dataset.contribution))]})`
    ).catch(()=>undefined)
    main?.close()
    if (child.exitCode === null && !child.killed) child.kill()
    throw new Error(`${error.message}\nlogs=${JSON.stringify(logs)}`)
  }
  return {
    ...run, main,expectDraft:text=>{run.expectedDraft=text},denyNextReview:reviewFixture?kind=>{run.denyReview=kind}:undefined,
    // Windows may drop the DevTools socket during sleep. Never relaunch,
    // select another target, or replay a command to recover an observation.
    async reconnectObserver(){
      if(!main.closed||child.exitCode!==null||child.killed)throw Error('Expected a disconnected observer on the original live process')
      const replacement=await until('same WebView2 target after disconnect',()=>Cdp.open(main.wsUrl),20000)
      this.main=main=replacement
    },
    async close(graceful = true) {
      try {
        if (graceful && !main.closed) await Promise.race([main.eval('window.rmtRequestClose(); true'), sleep(1500)])
      } catch {}
      const ended = await Promise.race([exit, sleep(4000).then(() => null)])
      if (ended === null && child.pid) {
        spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore', windowsHide: true })
        await Promise.race([exit, sleep(3000)])
      }
      main.close()
      return ended
    },
  }
}

async function setValue(client, selector, value, kind = 'input') {
  return client.eval(`(() => {
    const el = document.querySelector(${JSON.stringify(selector)});
    if (!el) throw new Error('missing element ${selector.replaceAll("'", "")}');
    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype
      : el.tagName === 'SELECT' ? HTMLSelectElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, ${JSON.stringify(value)});
    el.dispatchEvent(new Event(${JSON.stringify(kind)}, { bubbles: true }));
    return el.value;
  })()`)
}

async function until(label,fn,timeout=15000) {
  let reason
  const start=Date.now()
  while (Date.now()-start < timeout) {
    try {
      const value = await fn()
      if (value) return value
    } catch (error) { reason=error.message }
    await sleep(100)
  }
  throw new Error(`timeout: ${label} (${reason ?? 'condition not met'})`)
}

async function withBlockedEndpoint(fn) {
  // Hold only the test owner's activation endpoint, never a user profile.
  const handle = spawn('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command',
    "$ErrorActionPreference='Stop'; $f=[System.IO.File]::Open($env:RMT_TEST_ENDPOINT,'Open','Read','None'); try { [Console]::WriteLine('ready'); [void][Console]::ReadLine() } finally { $f.Dispose() }"],
    { windowsHide: true, env: { ...process.env, RMT_TEST_ENDPOINT: windowEndpoint }, stdio: ['pipe','pipe','inherit'] })
  const closed = once(handle, 'exit')
  try {
    const ready = await Promise.race([once(handle.stdout, 'data'), closed])
    assert.equal(String(ready[0]).trim(), 'ready')
    await fn()
  } finally {
    handle.stdin.end('\n')
    await closed
  }
}

function nativeWindow(app, {clickTaskNotification=false,island=false}={}) {
  // Query only frames belonging to this test process. Count duplicate frames
  // even if they share the first process and only one happens to be visible.
  const script = `
    $ErrorActionPreference='Stop'
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class TestWindow {
    delegate bool Callback(IntPtr h, IntPtr arg);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback fn, IntPtr arg);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int len);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint message, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    public static string Find(uint pid, bool clickTaskNotification) {
        var result = "missing";
        EnumWindows(delegate(IntPtr h, IntPtr arg) {
            uint owner;
            GetWindowThreadProcessId(h, out owner);
            if (owner != pid) return true;
            var title = new StringBuilder(120);
            GetWindowText(h, title, title.Capacity);
            if (title.ToString() != "${island?'若梦兔 · 灵动岛':'若梦兔 AI'}") return true;
            ${island?'if (GetForegroundWindow() == h) { result = "focused"; return false; }':''}
            if (result != "missing") { result = "multiple"; return false; }
            result = !IsWindowVisible(h) ? "hidden" : IsIconic(h) ? "minimized" : "visible";
            // Replay NIN_BALLOONUSERCLICK for our own hidden test frame. The
            // system banner itself can be suppressed by Windows Focus Assist.
            if (clickTaskNotification && result == "hidden" && !PostMessageW(h, 0x8000 + 0x617, IntPtr.Zero, new IntPtr((1 << 16) | 0x405)))
                throw new Exception("task notification callback failed");
            return true;
        }, IntPtr.Zero);
        return result;
    }
}
'@
    [TestWindow]::Find([uint32]$env:RMT_TEST_PID, $${clickTaskNotification})
  `
  const result = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', script], {
    env: { ...process.env, RMT_TEST_PID: String(app.child.pid) }, windowsHide: true, encoding: 'utf8', timeout: 8000,
  })
  if (result.status !== 0) throw result.error ?? new Error(result.stderr)
  return result.stdout.trim()
}

export {
  root, getTargets, waitTarget, Cdp, launch, setValue, sleep, until,
  startProcess, nativeWindow, windowEndpoint, withBlockedEndpoint,
}

// The workbench assigns a fresh module URL to every plugin activation.
export function macroModule(file){
  return `import(performance.getEntriesByType('resource').findLast(entry=>entry.name.endsWith('/${file}')).name)`
}

// Resolve the active revision rather than guessing a provider name.
export async function policySource(page,service='macro',set='automation'){
  const domains=await page.eval("import('./protocol.js').then(async({request})=>(await request('tools.catalog')).policyDomains)")
  const matches=domains.filter(d=>d.service===service&&d.set===set)
  if(matches.length!==1)throw Error('No unique source for '+service+' / '+set)
  return matches[0].id
}

// These fixtures exercise individual approval and denial after the initial
// scope review. Set only the macro policy in the temporary test profile.
export async function promptMacroTools(main,plugin,rawName){
  await main.eval(`import('./protocol.js').then(async ({request})=>{
    const catalog=await request('tools.catalog')
    const plugin=${JSON.stringify(plugin)}, rawName=${JSON.stringify(rawName)}
    const {stamp}=catalog.plugins.find(p=>p.name===plugin)
    const source=catalog.policyDomains.find(d=>d.service==='macro'&&d.set==='automation').id
    const params={plugin,stamp,source,mode:'prompt'}
    if(rawName){
      const tool=catalog.tools.find(t=>t.plugin===plugin&&t.rawName===rawName)
      Object.assign(params,{tool:tool.policyKey,definition:tool.definition})
    }
    const receipt=await request('tools.policy',params)
    const {publishCatalog}=await import('./plugin-runtime.js')
    publishCatalog(receipt)
  })`)
}

// Explicit migration of one legacy test macro through the normal settings API.
// Tests own their disposable profiles. Never infer trust from the library file.
export async function trustFixtureMacro(ui,id){
  return ui(`import('./protocol.js').then(async ({request})=>{
    const {revision}=await request('macro.open')
    const {rows}=await request('macro.permissions',{revision})
    const row=rows.find(m=>m.id===${JSON.stringify(id)})
    if(!row)throw Error('Missing fixture macro')
    if(!row.needsTrust)return
    const params={op:'trust',macroId:row.id,revision}
    const {ticket}=await request('macro.permission',params)
    await request('macro.permission',{...params,ticket})
  })`)
}
