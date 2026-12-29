import {h,icon} from '../../sdk/core.js'
import {request} from './bridge.js'
import {notify,detail,sessionButton} from '../../sdk/workspace.js'
import {catalog} from './tools.js'
const labels = {
  queued:'排队中', approval:'等待确认', running:'执行中', success:'已完成',
  denied:'已拒绝', error:'失败', stopped:'已停止',
}
const expanded = new WeakSet()
const receipts = new WeakMap()
// Keep raw results out of conversation JSON and future prompts.
const impact = {
  calculate:'将在本机计算表达式并发送结果',
  get_current_time:'将把当前时间发送给模型',
  wait:'将等待指定时间后继续',
  update_plan:'将更新本次对话的任务计划',
  read_file:'将发送文件正文',
  view_image:'选择「读取并发送」会将本机图片发送给支持视觉的模型',
  list_directory:'将发送当前目录中的名称和类型',
  write_file:'将在本机新建文件，不覆盖已有文件。将发送创建结果',
  append_file:'将向文件末尾追加文本',
  file_info:'将检查文件或目录是否存在并发送基本信息',
  create_directory:'将在本机新建目录',
  copy_path:'将复制文件或目录，目标不可已存在',
  move_path:'将移动或重命名文件或目录，目标不可已存在',
  recycle_path:'将把指定文件或空目录移到系统回收站',
  run_program:'将启动指定的本机程序，参数可改变系统。选择等待时将发送输出和退出码',
  http_request:'将向目标地址发送请求，并把响应正文发送给模型。请核对完整地址、请求头和正文',
  process_exists:'将检查指定进程是否正在运行',
  list_processes:'进程名称可能包含隐私信息。选择「列出并发送」会将查询结果发送给模型',
  close_process:'将请求关闭目标进程的窗口，请先保存工作',
  key_state:'仅读取指定按键的当前状态',
  export_screenshot:'将截取指定范围并写入新文件或替换剪贴板，截图本身不会发送给模型',
  find_combination:'将在同一帧内组合查找，发送各目标的匹配结果和坐标',
  read_control:'选择「读取并发送」会将控件内容发送给模型',
  set_control_state:'将改变目标控件的勾选或选择状态，请确认目标与操作',
  read_clipboard:'剪贴板可能含有敏感信息。选择「读取并发送」会将文本发送给模型',
  clipboard_has_text:'只发送剪贴板是否有文本，不发送正文',
  write_clipboard:'将替换系统剪贴板的内容',
  clear_clipboard:'将清空系统剪贴板的内容',
  window_exists:'将检查指定标题的窗口是否存在',
  get_window_info:'将获取窗口位置、尺寸和状态',
  move_window:'将移动指定窗口',
  resize_window:'将修改窗口尺寸',
  minimize_window:'将最小化窗口',
  maximize_window:'将最大化窗口',
  restore_window:'将还原窗口',
  set_window_topmost:'将修改窗口置顶状态',
  close_window:'将请求关闭窗口，请确认未保存的工作',
  edit_file:'将在原文件中替换唯一匹配的文本。将发送修改结果',
  search_files:'将搜索此目录及子目录，发送匹配路径、行号和文本片段',
  run_command:'将以当前用户权限运行 Windows PowerShell 并发送输出和退出码。命令可以修改文件和访问网络，停止无法撤销已生效的更改',
  list_windows:'将发送可见窗口的标题、标识和尺寸',
  list_controls:'控件名称可能包含隐私信息。选择「列出并发送」会把控件树中的名称、标识和状态等信息发送给模型',
  find_control:'选择「查找并发送」会把匹配控件的名称、标识和状态等信息发送给模型',
  invoke_control:'将执行目标控件的默认操作，可能提交数据或更改应用状态。请核对目标控件',
  set_control_value:'将写入目标控件并替换原有内容。请核对控件和写入内容',
  focus_window:'将切换到目标窗口并发送切换结果',
  get_pixel_color:'在本机读取目标窗口像素，仅发送坐标和颜色',
  find_color:'在本机搜索目标窗口画面，仅发送匹配结果，不发送图片',
  capture_window:'仅截取目标窗口的客户区。选择「截图并发送」会将图片发送给支持视觉的模型',
  click_window:'向目标窗口发送点击操作，默认为左键单击',
  screen_mouse:'按屏幕坐标操作真实鼠标，支持桌面和跨窗口拖动',
  press_key:'向目标窗口发送按键并释放',
  key_chord:'将向当前焦点控件发送组合键，可能触发快捷操作',
  type_text:'向目标窗口输入文字，请核对目标和内容',
  move_mouse:'向目标窗口发送鼠标移动操作',
  scroll_mouse:'将在指定位置滚动鼠标滚轮',
  drag_mouse:'将按住鼠标键从起点拖至终点，再释放',
  input_sequence:'将按顺序执行以上全部步骤。停止时会尝试释放按键，已经生效的操作无法撤销',
  find_image:'将在本机比对模板，只发送匹配位置和分数',
  find_images:'将用同一帧画面比对多个模板，只发送各模板的匹配结果',
  find_color_pattern:'将在本机搜索多点颜色，只发送匹配结果',
  list_ocr_languages:'将发送本机可用的 OCR 语言和默认语言',
  read_text:'在本机识别。选择「识别并发送」会把文字与行框发送给模型，图片留在本机',
  find_text:'在本机识别。选择「查找并发送」会把匹配文字和位置发送给模型，图片留在本机',
}
// History can reference a disconnected server that no longer appears in the catalog.
function externalTool(name) {
  const item = catalog.get(name)
  if (item?.group === 'external') return item
  const separator = name.indexOf('__')
  if (!item && separator > 0) return {server:name.slice(0,separator),rawName:name.slice(separator+2)}
}

export function updateStep(job,step,ticket,{rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,receipt,question,sessionPreview}) {
  if (sessionPreview) job.sessionPreview = sessionPreview
  const reply = job.reply
  reply.steps ??= []
  // Only the final response goes into later turns. A model may stream an
  // interim introduction before it decides to request a tool.
  if (step.round !== job.round) {
    job.round = step.round
    reply.content = ''
  }
  reply.steps[step.seq-1] = step
  const external = externalTool(step.name)
  if (receipt && !external) {
    receipts.set(step,receipt)
    if (receipt.image || receipt.steps || receipt.lines || step.name==='read_clipboard') expanded.add(step)
    if (receipt.steps) {
      for (const previous of reply.steps) if (previous !== step && previous.name === 'update_plan') expanded.delete(previous)
    }
  }
  if (ticket) job.approval = {seq:step.seq,ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,question,external}
  else if (job.approval?.seq === step.seq) job.approval = null
}

export function interruptSteps(message) {
  for (const step of message.steps ?? []) {
    if (['queued','running','approval'].includes(step.state)) step.state = 'stopped'
  }
}

function approvalView(step,job) {
  const card = h('div','permission')
  const actions = h('div','permit-actions')
  const {ticket,rememberable,canSave,chatPlugin,groupTools,sendPreview,preview,question,external} = job.approval
  const group = external && chatPlugin ? h('input') : null
  const buttons = []
  if (question) {
    actions.classList.add('question-options')
    question.options.forEach((text,i) => buttons.push(['choice-'+i,text,'choice-'+i]))
    buttons.push(['deny-tool','跳过问题','deny'])
  } else {
    buttons.push(['deny-tool','拒绝','deny'])
    if (rememberable || canSave || group) buttons.push(['allow-chat','本次对话允许','chat'])
    if (canSave) buttons.push(['allow-always','始终允许此工具用于对话','always'])
    if (sendPreview) buttons.push(['allow-local','仅在本机预览','local'])
    buttons.push(['allow-once',sendPreview ?? '允许一次','once'])
  }
  for (const [key,label,decision] of buttons) {
    const btn = h('button',decision === 'once' ? 'primary' : '',label)
    btn.dataset.role = key
    btn.onclick = async () => {
      if (job.approval?.ticket !== ticket || btn.hidden) return
      const choice = decision === 'chat' && group?.checked ? 'chat-plugin' : decision
      for (const button of actions.children) button.disabled = true
      if (group) group.disabled = true
      try {
        await request('ai.decide',{id:job.id,ticket,decision:choice})
      } catch (error) {
        if (job.approval?.ticket !== ticket) return
        notify(detail(error))
        for (const button of actions.children) button.disabled = false
        if (group) group.disabled = false
      }
    }
    actions.append(btn)
  }
  if (question) {
    card.append(h('strong','',question.question),
      h('p','', '你的选择会发送至 ',h('bdi','',job.base),'。后续操作仍需单独确认。'),actions)
    return card
  }
  if (external) {
    const code = h('pre','tool-preview')
    code.textContent = typeof preview === 'string' ? preview : JSON.stringify(preview,null,2)
    card.append(
      h('strong','',icon('lock'),'允许调用外部工具吗？'),
      h('code','path','插件　',h('bdi','',external.plugin),'\n服务　',h('bdi','',external.server),'\n工具　',h('bdi','',external.rawName)),
      h('p','', '以下参数将交给本地服务 ',h('bdi','',external.server),' 执行。执行结果将发送至模型服务 ',h('bdi','',job.base),'。'),
      code,
    )
  } else {
    card.append(
      h('strong','',icon('lock'),'允许'+(catalog.get(step.name)?.title ?? step.name)+'吗？'),
      h('code','path',step.input),
    )
    if (preview) card.append(h('pre','tool-preview',preview))
    card.append(
      h('p','',(impact[step.name] ?? '将执行此工具并发送结果')+'。'),
      h('p','', '模型服务　',h('bdi','',job.base)),
    )
  }
  if (rememberable) card.append(h('p','', '「本次对话允许」仅限此工具访问当前路径，重启后失效。'))
  if (canSave) {
    const files = catalog.get(step.name)?.group === 'files'
    const scope = files ? '所有路径和参数' : '所有参数'
    card.append(h('p','',(rememberable ? '' : '「本次对话允许」适用于此工具的'+scope+'。')+
      '始终允许后，所有对话都可用任意参数调用此工具'+(files ? '，访问任意路径' : '')+'。宏、录制和插件视图仍需单独授权。'))
  }
  if (group) {
    group.type = 'checkbox'
    group.dataset.role = 'approval-group'
    const always = actions.querySelector('[data-role=allow-always]')
    const list = h('pre','tool-preview',groupTools.join('\n'))
    list.hidden = true
    const scope = card.lastElementChild
    group.onchange = () => {
      if (always) always.hidden = group.checked
      scope.hidden = group.checked
      list.hidden = !group.checked
      // Keep the approval buttons above the composer as the list expands.
      actions.scrollIntoView({block:'nearest'})
    }
    card.append(h('label','approval-group',group,'本次对话一并允许该插件的 '+groupTools.length+' 个已选工具（所有参数）'),list)
  }
  card.append(actions)
  return card
}

function showReceipt(info,value) {
  if (!value) return
  if (value.image?.startsWith('data:image/png;base64,')) {
    const image = h('img','window-shot')
    image.alt = '工具返回的图片'
    image.src = value.image
    info.append(image)
  }
  if (value.choice) info.append(h('div','',value.question),h('div','', '已选择　',value.choice))
  for (const item of value.steps ?? []) {
    const mark = {pending:'○',in_progress:'◉',completed:'✓'}[item.status]
    info.append(h('div','plan-item '+item.status,h('span','',mark),item.text))
  }
  for (const text of [value.stdout,value.stderr]) {
    if (text) info.append(h('pre','tool-preview',text))
  }
  for (const p of value.processes??[]) info.append(h('code','',p.name+' · '+(p.process_id??p.pid)))
  if (typeof value.text === 'string') info.append(h('pre','tool-preview',value.text || (value.lines?'没有识别出文字':'没有文本')))
  for (const lang of value.languages ?? []) {
    info.append(h('div','',lang.name,' · ',lang.tag,lang.tag===value.default_language?' · 默认':''))
  }
  const position = (match) => {
    const score = typeof match.score==='number' ? ' · '+(match.score*100).toFixed(1)+'%' : ''
    return (match.text ? match.text+'　' : '') + '中心 ('+match.center_x+', '+match.center_y+')'+score
  }
  for (const target of value.targets ?? []) {
    info.append(h('div','', (target.type?'目标 ':'模板 ')+(target.index+1)+'　',target.found ? target.matches.map(position).join('、') : '未命中'))
  }
  for (const match of value.matches ?? []) {
    info.append(h('code','',match.path ? match.path+(match.line ? ' · 第 '+match.line+' 行' : '') : position(match)))
    if (match.snippet) info.append(h('pre','tool-preview',match.snippet))
  }
  for (const item of value.windows ?? []) {
    info.append(h('div','',item.title,' · ',item.width+' × '+item.height))
  }
  const controls = value.controls ?? (value.found && value.control_type ? [value] : [])
  if (controls.length) info.append(h('pre','tool-preview',controls.map(item => {
    const parent = [item.parent_name,item.parent_id].filter(Boolean).join(' / ')
    const row = [item.control_type,item.name,item.automation_id && 'ID '+item.automation_id,
      parent && '父控件 '+parent,item.enabled === false && '已禁用',item.offscreen && '屏幕外',
      item.can_invoke && '可调用',item.can_set_value && '可填写',
      item.checked === true && '已勾选',item.checked === false && '未勾选',
      item.selected === true && '已选中',item.selected === false && '未选中']
    return '  '.repeat(item.depth ?? 0)+row.filter(Boolean).join(' · ')
  }).join('\n')))
}

export function toolTrace(message,job) {
  if (!message.steps?.length) return null
  const trace = h('div','tool-trace')
  for (const step of message.steps) {
    const {name,input,output,state} = step
    const el = h('div','tool-step')
    el.dataset.role = 'tool-call'
    el.dataset.state = state
    if (state === 'approval' && job?.approval?.seq === step.seq && job.reply === message) {
      el.append(approvalView(step,job))
    } else {
      const external = externalTool(name)
      const title = external?.rawName || catalog.get(name)?.title || name
      const short = external ? external.server : input.startsWith('「') ? input.split('」 · ')[0].replace(/^「/,'') :
        name === 'calculate' ? input : input.split(/[\\/]/).at(-1)
      const glyph = {success:'check',denied:'lock',error:'close',stopped:'stop'}[state] ?? 'reload'
      const summary = h('summary','',icon(glyph),h('span','step-name',title),
        h('span','step-subject',short),h('span','step-result',!external && state === 'success' ? output : labels[state]),icon('down'))
      const receipt = receipts.get(step)
      const info = h('div','step-info')
      if (!receipt?.steps && !receipt?.image) info.append(h('div','',`第 ${step.round} 轮 · ${name} · ${labels[state]}`))
      if (!external) {
        if (input && !receipt?.image) info.append(h('code','',input))
        if (output && !receipt?.steps && !receipt?.image) info.append(h('div','',output))
        showReceipt(info,receipt)
      }
      const details = h('details','',summary,info)
      details.open = expanded.has(step)
      details.ontoggle = () => details.open ? expanded.add(step) : expanded.delete(step)
      el.append(details)
      // Only host-produced error summaries are stored here. Tool results,
      // argument previews and the external service's raw error stay hidden.
      if (external && state === 'error' && output) el.append(h('div','step-hint',output))
    }
    trace.append(el)
  }
  if (job?.reply === message && job.sessionPreview) trace.append(sessionButton(job))
  return trace
}
