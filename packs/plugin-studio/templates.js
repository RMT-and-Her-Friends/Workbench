export const templates=[
  ['counter','轻计数','独立工作区 · 按钮交互','studio-counter','counter'],
  ['note','随手记','独立工作区 · 本地存储','studio-notes','note'],
  ['tasks','任务计数','标题栏按钮 · 任务订阅','task-meter','tasks'],
  ['blank','空白工作区','最小入口 · 自定义页面','draft-board','file']
]
const common=`*{box-sizing:border-box}
:root{color-scheme:dark}
body{margin:0;background:#191c22;color:#f5f7fa;font:14px/1.6 system-ui,"Microsoft YaHei UI",sans-serif}
button,textarea{font:inherit;color:inherit}
button{cursor:pointer;border:1px solid #414852;background:#292e37;padding:7px 14px;border-radius:8px}
button:disabled{opacity:.48;cursor:default}
button:not(:disabled):hover{filter:brightness(1.12)}
:focus-visible{outline:2px solid #9ce0cc;outline-offset:3px}
`
const counter={
 'main.js':`export function activate(ctx) {
  const value = document.querySelector('output')
  const minus = document.querySelector('#minus')
  let count = 0

  function render() {
    value.textContent = String(count).padStart(2, '0')
    minus.disabled = count === 0
  }

  document.querySelector('#plus').onclick = () => {
    count++
    render()
  }
  minus.onclick = () => {
    count = Math.max(0, count - 1)
    render()
  }
  document.querySelector('#reset').onclick = () => {
    count = 0
    render()
    console.log('计数已归零')
  }
  render()
}
`,
 'layout.html':`<template data-view="content">
  <main>
    <div class="heading"><i></i> 本次计数</div>
    <output aria-live="polite">00</output>
    <div class="actions">
      <button id="minus" aria-label="减一">−</button>
      <button id="plus" aria-label="加一">＋</button>
    </div>
    <button id="reset">重置计数</button>
  </main>
</template>
`,
 'style.css':common+`body{min-height:100vh;display:grid;place-items:center;background-color:#171a20;background-image:radial-gradient(#333842 .9px,transparent 1px);background-size:16px 16px}
main{text-align:center;width:min(86vw,300px);border:1px solid #3d4351;border-radius:20px;padding:22px;background:linear-gradient(145deg,#292f3b,#21252e);box-shadow:0 12px 40px #0003}
.heading{display:flex;align-items:center;justify-content:center;gap:8px;color:#c3cbd8;font-size:13px;letter-spacing:2px}
i{height:7px;width:7px;background:#7ce2bd;border-radius:50%}
output{display:block;font:600 clamp(46px,17vw,78px)/1.45 Consolas,monospace;letter-spacing:-.04em}
.actions{display:flex;justify-content:center;gap:12px}
.actions button{font-size:24px;line-height:1;width:72px;height:45px;border-radius:12px}
#plus{background:#8ce4c8;color:#102e26;border:0}
#reset{font-size:13px;color:#a9b2c0;background:none;border:none;margin:12px auto -5px}
`
}
const note={
 'layout.html':`<template data-view="content">
  <main>
    <h1>随手记</h1>
    <textarea aria-label="笔记" placeholder="写下想法…" maxlength="8000"></textarea>
    <footer>
      <button id="save">保存</button>
      <button id="undo">找回上一版</button>
      <output aria-live="polite"></output>
    </footer>
  </main>
</template>
`,
 'style.css':common+`main{margin:4vh auto;width:min(88%,740px)}
h1{font-size:20px}
textarea{width:100%;height:55vh;min-height:100px;padding:14px;resize:none;border:1px solid #434852;border-radius:12px;background:#222630;line-height:1.8}
footer{display:flex;align-items:center;gap:10px;margin-top:10px;flex-wrap:wrap}
#save{background:#8ce4c8;color:#152a23}
output{color:#a6c5ff;font-size:12px}
`,
 'main.js':`export async function activate(ctx) {
  const get = s => document.querySelector(s)
  const note = get('textarea'), save = get('#save')
  const undo = get('#undo'), msg = get('output')
  save.disabled = undo.disabled = true
  let data
  try {
    data = await ctx.storage.get('note') ?? {text:'', last:''}
    if (typeof data.text !== 'string' || typeof data.last !== 'string') throw Error()
    note.value = data.text
  } catch {
    msg.textContent = '读取失败，已暂停保存'
    return
  }
  function sync() {
    save.disabled = !note.value.trim() || note.value === data.text
    undo.disabled = !data.last || note.value !== data.text
  }
  note.oninput = () => {
    sync()
    msg.textContent = !note.value.trim() ? '空白不会覆盖笔记'
      : note.value === data.text ? '' : '未保存'
  }
  undo.onclick = () => {
    note.value = data.last
    note.oninput()
  }
  save.onclick = async () => {
    note.readOnly = save.disabled = undo.disabled = true
    const next = {text:note.value, last:data.text}
    try {
      await ctx.storage.set('note', next)
      data = next
      msg.textContent = '已保存'
    } catch {
      msg.textContent = '保存失败，请重试'
    } finally {
      note.readOnly = false
      sync()
    }
  }
  sync()
}
`
}
const tasks={
 'main.js':`export function activate(ctx) {
  const button = ctx.views.h('button')
  button.textContent = '进行中 0'
  ctx.views.mount('titlebar', button)
  ctx.tasks.subscribe(({active}) => {
    button.textContent = '进行中 ' + active.length
  })
  button.onclick = () => {
    const nav = ctx.services.get('tasks.navigation', 1)
    if (nav) nav.open()
    else ctx.notify('请先启用任务中心')
  }
}
`
}
const blank={
 'main.js':`export function activate(ctx) {
  const title = document.querySelector('h1')
  title.textContent = '你好，' + ctx.id
}
`,
 'layout.html':'<template data-view="content">\n  <main><h1></h1></main>\n</template>\n',
 'style.css':common+'main{padding:24px}\n'
}
export function create(kind,name,title){
  const workspace=kind!=='tasks'
  const capabilities=workspace?['sdk.workspace.v3']:['sdk.workbench.v1','tasks.v1']
  const frontend=workspace?
    {api:1,layout:true,permissions:kind==='note'?['workspace','storage']:['workspace'],workspace:{title,order:80},views:['content']}:
    {api:1,permissions:['tasks.summary'],views:['titlebar'],uses:{'tasks.navigation':1}}
  const doc={$schema:'https://agent-plugins.org/schemas/1.1.0/plugin.schema.json',
    name,displayName:title,version:'1.0.0',
    extensions:{'local.rmt.workbench':{requires:{host:'>=0.9.7, <1.0.0',capabilities},frontend}}}
  return {'plugin.json':JSON.stringify(doc,null,2)+'\n',...{counter,note,tasks,blank}[kind]}
}
