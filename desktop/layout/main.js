// 主窗口拥有编辑和模拟任务状态。灵动岛只发送动作名和目标编号。
const deskWindow = window.__TAURI__.window.getCurrentWindow()
const islandChannel = new BroadcastChannel('workbench-island')
function controls() {
  return '<div class="dragSpace grow" title="双击切换窗口大小" data-tauri-drag-region></div>' +
    '<div class="winButtons">' +
    btn('', 'minimizeDemo()', 'minimize', 'bare', '最小化到托盘') +
    btn('', 'deskWindow.toggleMaximize()', compactWindow ? 'maximize' : 'restore',
      'bare', compactWindow ? '最大化' : '向下还原') +
    btn('', 'closeDesktop()', 'x', 'bare exit', '关闭窗口') + '</div>'
}
async function syncDesktopSize() {
  const restored = !(await deskWindow.isMaximized())
  if (restored === compactWindow) return
  compactWindow = restored
  const bar = document.querySelector('.global')
  if (bar) bar.outerHTML = globalBar()
}
window.addEventListener('resize', syncDesktopSize)
window.addEventListener('load', syncDesktopSize)
function minimizeDemo() {
  if (rcOn()) rcPause()
  deskWindow.hide()
}
async function restoreDemo() {
  await deskWindow.show()
  await deskWindow.unminimize()
  await deskWindow.setFocus()
}
function closeDesktop() {
  if (gsVal.close === '收起到托盘') return minimizeDemo()
  confirmChange('关闭工作台', '<p>收起窗口后任务继续运行。退出工作台会停止全部任务。</p>' +
    btn('收起窗口', "$('#dlg').close();minimizeDemo()", 'minimize', 'nav') +
    btn('退出工作台', "$('#dlg').close();stopAll();deskWindow.close()", 'stop', 'nav'))
}
function tideSettings() {
  restoreDemo()
  di.pinned = false
  openRun = false
  go(14, true)
  gsPage(4)
  island()
}

let lastIslandFrame = '', scheduledIsland = false
function island() {
  if (scheduledIsland) return
  scheduledIsland = true
  queueMicrotask(sendIslandFrame)
}
function sendIslandFrame() {
  scheduledIsland = false
  const tasks = diIds()
  if (!tasks.includes(di.pick)) di.pick = tasks[0]
  const frame = JSON.stringify({
    markup: openRun ? tdPanel(tasks) : tdMini(tasks),
    open: openRun, thin: tideThin(), edge: tide.edge, ratio: tide.ratio,
    shape: tide.shape, theme: tide.theme, size: tide.size, motion: tide.motion,
    density: document.body.dataset.density, dark: document.body.classList.contains('dark'),
    accent: document.body.style.getPropertyValue('--c')
  })
  if (frame === lastIslandFrame) return
  lastIslandFrame = frame
  islandChannel.postMessage(frame)
}
function islandAction(action) {
  switch (action) {
    case 'diOpen(true)': return diOpen(true)
    case 'diOpen(false)': return diOpen(false)
    case 'di.pinned=!di.pinned;island()': di.pinned = !di.pinned; return island()
    case 'tideSettings()': return tideSettings()
    case 'diTrigger()': return diTrigger()
    case 'diBatch()': return diBatch()
    case 'diPanic()': return diPanic()
    case 'diDock()': return diDock()
    case 'tdRecord()': restoreDemo(); return tdRecord()
    case 'rcPause()': return rcPause()
    case 'rcStart()': return rcStart()
    case 'rcStop();diOpen(false)': rcStop(); return diOpen(false)
  }
  const tab = /^diTab\('(任务|最近|启动|录制)'\)$/.exec(action)
  if (tab) return diTab(tab[1])
  const match = /^(diFocus|diStart|diJump|diRecent|diPause|diStop|advance)\((\d+)\)$/.exec(action)
  if (!match) return
  const i = Number(match[2])
  if (!db[i] || (!activeRuns[i] && !['diStart','diRecent'].includes(match[1]))) return
  const commands = {diFocus, diStart, diJump, diRecent, diPause, diStop, advance}
  commands[match[1]](i)
}
islandChannel.onmessage = ({data}) => {
  switch (data.type) {
    case 'cover':
      tide.cover = data.cover
      if (tide.cover && tide.avoid) {
        di.pinned = false
        openRun = tide.hover = false
      }
      return island()
    case 'ready': lastIslandFrame = ''; return island()
    case 'enter': return tideIn()
    case 'leave': return tideOut()
    case 'hover': return tdHover(data.tab)
    case 'unhover': return clearTimeout(tide.tabTimer)
    case 'wheel': {
      const tasks = diIds()
      if (openRun || !tasks.length) return
      di.pick = tasks[(tasks.indexOf(di.pick) + data.delta + tasks.length) % tasks.length]
      return island()
    }
    case 'dock':
      tide.edge = data.edge
      tide.ratio = data.ratio
      tide.drag = data.dragging ? {active:true} : null
      clearTimeout(tide.enter)
      clearTimeout(tide.away)
      return island()
    case 'action': return islandAction(data.action)
  }
}
