// 原型内部用数组下标定位内容，只有绑定了库标识的条目才参与持久化。
window.workspaceStore = (() => {
  const invoke = window.__TAURI__.core.invoke
  const keys = new Map()
  const copies = []
  const copySources = new Map()
  const indices = new Map()
  const real = new Set()
  // 撤销、重做和移动保留 uid，复制出来的新行单独分配库标识。
  const stepIds = new Map()
  // 行只携带来源索引，复制、剪贴、撤销时不经过原始参数的解析和重写。
  const originals = new Map()
  const modes = {tap:'单击',down:'按下',up:'松开'}
  const actions = {press:4,down:9,up:10}
  function keyboardRow(step) {
    if (!['press','chord'].includes(step.kind) || typeof step.value!=='string' ||
        !Object.hasOwn(modes,step.keyMode??'tap') ||
        typeof (step.duration??'25')!=='string' || typeof (step.sides??false)!=='boolean') return
    const mode = step.keyMode??'tap'
    const k = step.kind==='chord'?8:actions[step.keyAction]??actions[mode]??4
    // 旧库省略时长时执行器使用 25 ms，新行采用属性面板的 50 ms。
    return treeStep(k,step.value,0,0,{press:modes[mode],hold:step.duration??'25',sides:step.sides})
  }
  const spaces = {screen:'屏幕坐标',window:'窗口坐标',client:'客户区坐标',cursor:'相对当前位置'}
  const buttons = {left:'左键',right:'右键',middle:'中键',x1:'侧键 1',x2:'侧键 2'}
  const clicks = {single:'单击',double:'双击',down:'按下',up:'松开'}
  const codeFor = (labels,label) => Object.keys(labels).find(key=>labels[key]===label)
  function mouseRow(step) {
    if (step.kind==='scroll') {
      const delta = step.delta??'1'
      if (typeof delta!=='string' || !/^-?[1-9]\d*$/.test(delta) ||
          typeof (step.horizontal??false)!=='boolean') return
      const negative = delta.startsWith('-')
      const dir = step.horizontal ? (negative?'左':'右') : (negative?'下':'上')
      return treeStep(7,'向'+dir+' '+delta.replace(/^-/,'')+' 格')
    }
    if (!['click','move'].includes(step.kind) || typeof step.value!=='string' ||
        (step.space!=null && !Object.hasOwn(spaces,step.space)) ||
        typeof (step.offset??'')!=='string') return
    const parts = (step.offset||'0,0').split(/[,，]/).map(s=>s.trim())
    if (parts.length!==2 || parts.some(s=>!s)) return
    const fields = {base:spaces[step.space],dx:parts[0],dy:parts[1]}
    if (step.kind==='move') return treeStep(6,step.value,0,0,fields)
    if (!Object.hasOwn(buttons,step.button??'left') || !Object.hasOwn(clicks,step.clickMode??'single')) return
    return treeStep(2,step.value,0,0,{...fields,button:buttons[step.button??'left'],count:clicks[step.clickMode??'single']})
  }
  function mouseEdits([k,v,m],step) {
    const edits = {}
    if (k===7) {
      // 滚轮面板仅修改方向和格数，原来的目标位置仍由库保留。
      const {delta,horizontal} = svWheel(v)
      if ((step.delta??'1')!==delta) edits.delta=delta
      if (!!step.horizontal!==horizontal) edits.horizontal=horizontal
      return edits
    }
    if (v!==step.value) edits.value=v
    const space = codeFor(spaces,m.base)??null
    if (space!==(step.space??null)) edits.space=space
    const offset = [m.dx??0,m.dy??0].join(',')
    if (offset!==(step.offset||'0,0').split(/[,，]/).map(s=>s.trim()).join(',')) edits.offset=offset
    if (k===2) {
      const button = codeFor(buttons,m.button??'左键')
      const mode = codeFor(clicks,m.count??'单击')
      if (button!==(step.button??'left')) edits.button=button
      if (mode!==(step.clickMode??'single')) edits.clickMode=mode
    }
    return edits
  }
  function loadInstruction(raw) {
    const step = JSON.parse(raw)
    let row
    if (!step.children?.length && !step.alternates?.length) {
      if (step.kind==='wait' && typeof step.value==='string' &&
          /^\d+$/.test(step.value) && Number(step.value)<=3600000) {
        row = treeStep(3,step.value+' ms')
      } else if (step.kind==='text' && typeof step.value==='string' && !/[\r\n]/.test(step.value)) {
        row = treeStep(5,step.value)
      } else {
        row = keyboardRow(step) || mouseRow(step)
      }
    }
    row ??= storedRow(step)
    const m = row[2]
    Object.assign(m,{origin:m.uid,off:step.disabled,bp:step.breakpoint,note:step.note})
    originals.set(m.uid,{raw,step})
    stepIds.set(m.uid,step.id)
    return row
  }
  // 与指令插件清单使用同一份描述，编辑器无需了解具体插件。
  function extensionRow(descriptor,params={}) {
    return loadInstruction(JSON.stringify({
      value:'',...params,id:crypto.randomUUID(),kind:'extension',
      instruction:descriptor.id,instructionName:descriptor.label,outputType:descriptor.output
    }))
  }
  function needsLocal(i,row) {
    const names = db[i].localNames
    if (!names?.length) return false
    const {raw,edits} = saveInstruction(row)
    const step = {...JSON.parse(raw),...edits}
    function depends(value) {
      if (typeof value==='string') return names.includes(value) ||
        (value.match(/\$[\p{L}\p{N}_]+/gu)??[]).some(token=>names.includes(token.slice(1)))
      return value && typeof value==='object' && Object.values(value).some(depends)
    }
    return depends(step)
  }
  function saveInstruction(row) {
    const [k,,m] = row
    if (!stepIds.has(m.uid)) stepIds.set(m.uid,crypto.randomUUID())
    const id = stepIds.get(m.uid)
    const original = originals.get(m.origin)
    const keyboard = keyboardSteps.includes(k)
    const mouse = svMouse(row)
    let step = original?.step
    if (!step) {
      if (keyboard) step={id,kind:k===8?'chord':'press',value:row[1],foreground:k===8}
      else if (k===3) step={id,kind:'wait',value:svWaitValue(row)}
      else if (k===5) step={id,kind:'text',value:row[1]}
      else if (k===7) step={id,kind:'scroll',value:'0,0',space:'cursor'}
      else if (mouse) step={id,kind:k===2?'click':'move',value:row[1]}
      else throw Error('找不到原始指令')
    }
    const edits = mouse ? mouseEdits(row,step) : {}
    if (keyboard) {
      const action = k===9?'down':k===10?'up':'press'
      const mode = Object.keys(modes).find(key=>modes[key]===m.press) ??
        (action==='press'?'tap':action)
      if (step.value!==row[1]) edits.value=row[1]
      if (!original || mode!==(step.keyMode??'tap')) edits.keyMode=mode
      if (String(m.hold??50)!==(step.duration??'25')) edits.duration=String(m.hold??50)
      if (!!m.sides!==!!step.sides) edits.sides=!!m.sides
      // 操作方式可以独立于指令标题修改，重开时保留原来的指令。
      if (k!==8 && (actions[step.keyAction]??actions[mode]??4)!==k) edits.keyAction=action
    }
    if (k===3 && step.value!==svWaitValue(row)) edits.value=svWaitValue(row)
    if (k===5 && step.value!==row[1]) edits.value=row[1]
    if (step.disabled!==m.off) edits.disabled=!!m.off
    if (step.breakpoint!==m.bp) edits.breakpoint=!!m.bp
    if (step.note!==m.note) edits.note=m.note??null
    return {id,copyPath:m.copyPath,raw:original?.raw??JSON.stringify(step),edits}
  }
  const bins = new WeakMap()
  let source, revision, last, lastPrefs, pending, ready = false
  const preferences = () => ({navigation:{...navPrefs},lineNumbers:edNumbers})
  function bind(i, key, content = false) {
    if (indices.has(key)) throw Error('自动化库内容标识重复')
    keys.set(i,key)
    indices.set(key,i)
    if (content) real.add(i)
  }
  const fromKeys = list => (list ?? []).map(key=>indices.get(key)).filter(i=>i!==undefined)
  const toKeys = list => list.map(i=>keys.get(i)).filter(Boolean)
  function restore() {
    const prefs = source.preferences
    for (const k of Object.keys(navPrefs)) {
      if (typeof prefs.navigation?.[k]==='boolean') navPrefs[k]=prefs.navigation[k]
    }
    if (typeof prefs.lineNumbers==='boolean') edNumbers=prefs.lineNumbers
    document.body.classList.toggle('edNoNum',!edNumbers)
    const w = source.workspace
    const layout = w.layoutA ?? {}
    bind(cm.root,'@library')
    bind(13,'@tools')
    bind(14,'@preferences')
    bind(px.id,'@archive')
    const rows = [...source.items,...source.trash.flatMap(group=>group.items)]
    for (const row of rows) {
      const macro = row.kind==='macro'
      const i = add(row.name,-1,macro?3:-1,macro?'手动':'')
      bind(i,row.id,true)
      copySources.set(i,row.id)
      if (Number.isInteger(layout.ranks?.[row.id])) db[i].rank = layout.ranks[row.id]
      db[i].on = row.enabled!==false
      db[i].fold = w.folded?.includes(row.id) ?? false
      if (macro) {
        db[i].storedSteps = true
        db[i].localNames = row.localNames
        db[i].s = (row.instructions??[]).map(loadInstruction)
        uPrepare(i)
      }
    }
    for (const row of rows) {
      const i = indices.get(row.id)
      db[i].p = indices.get(row.parent) ?? -1
    }
    cm.bin = source.trash.map(group=>{
      const a = fromKeys(group.roots)
      const all = fromKeys(group.items.map(item=>item.id))
      for (const i of all) db[i].trashed = true
      const bin = {a,all,p:db[a[0]].p,pins:fromKeys(layout.binPins?.[group.id])}
      bins.set(bin,group.id)
      return bin
    })
    wsSeen = real.size>0
    wsAuto = layout.auto!==false
    wsLast = fromKeys(w.recentlyOpened).filter(wsValid)
    stLast = wsLast.filter(i=>real.has(i)&&db[i].k===3).slice(0,6)
    pinned = fromKeys(layout.pinned).filter(wsValid)
    wsPins = fromKeys(layout.tabPins).filter(wsValid)
    wsClosed = fromKeys(layout.closed).filter(wsValid)
    tabs = fromKeys(w.tabs).filter(wsValid)
    if (!wsAuto) {
      wsClosed = [...new Set([...tabs.reverse(),...wsClosed])]
      tabs = []
      wsPins = []
    }
    const active = indices.get(w.active)
    id = tabs.includes(active)?active:wsHome
    hiddenLeft = w.left===false
    widths.left = w.leftWidth ?? 0
    widths.right = w.rightWidth ?? 0
    for (const [i,key] of keys) {
      if (layout.positions?.[key]) wsPositions[i] = layout.positions[key]
      if (typeof layout.right?.[key]==='boolean') railStateFor(i,layout.right[key])
    }
    if (id!==wsHome && db[id].k===3) uLast = id
    if (id!==wsHome && typeof w.right==='boolean') railStateFor(id,w.right)
  }
  function railStateFor(i,visible) {
    workRails[i] = {tab:'属性',hidden:!visible,object:false,wide:false}
  }
  function created(i,sub) {
    const row = db[i]
    if (row.s.length) return
    if (sub!==null && (db[sub].p<0 || real.has(db[sub].p))) bind(sub,crypto.randomUUID(),true)
    if (row.p<0 || real.has(row.p)) {
      bind(i,crypto.randomUUID(),true)
      if (row.k===3) row.storedSteps = true
    }
  }
  function canCopy(all,p) {
    return (p<0 || real.has(p)) && all.every(i=>real.has(i) && !svLimit(i))
  }
  function copied(dict) {
    for (const [source,i] of dict) {
      bind(i,crypto.randomUUID(),true)
      copySources.set(i,copySources.get(source))
      for (const [, ,meta] of db[i].s??[]) (meta.copyPath??=[]).push(copies.length)
    }
    copies.push(Object.fromEntries([...dict].map(([from,to])=>[keys.get(from),keys.get(to)])))
  }
  function entry(i) {
    const row = db[i]
    if (row.p>=0 && !real.has(row.p)) throw Error('不能将库内容移入模拟示例')
    const instructions = row.storedSteps && !svLimit(i) ? row.s.map(saveInstruction) : undefined
    const copyFrom = copySources.get(i)===keys.get(i) ? undefined : copySources.get(i)
    return {instructions,copyFrom,enabled:row.on,id:keys.get(i),parent:keys.get(row.p)??null,name:row.n,kind:row.k===3?'macro':'folder'}
  }
  function collect() {
    wsRemember()
    const items = [...real].filter(i=>!db[i].trashed)
    const binPins = {}
    const trash = []
    for (const bin of cm.bin) {
      const roots = bin.a.filter(i=>real.has(i))
      if (!roots.length) continue
      if (!bins.has(bin)) bins.set(bin,crypto.randomUUID())
      const key = bins.get(bin)
      binPins[key] = toKeys(bin.pins)
      trash.push({id:key,roots:toKeys(roots),items:bin.all.filter(i=>real.has(i)).map(entry)})
    }
    const right = {}, positions = {}, ranks = {}
    for (const [i,key] of keys) {
      if (real.has(i) && Number.isInteger(db[i].rank)) ranks[key] = db[i].rank
      if (workRails[i]) right[key] = !workRails[i].hidden
      if (wsPositions[i]) positions[key] = wsPositions[i]
    }
    const workspace = {
      tabs:toKeys(tabs.filter(wsValid)), active:keys.get(id)??null,
      recentlyOpened:toKeys(wsLast.filter(wsValid)),
      folded:toKeys(items.filter(i=>db[i].fold)), left:!hiddenLeft,
      leftWidth:widths.left||null,rightWidth:widths.right||null,
      layoutA:{auto:wsAuto,tabPins:toKeys(wsPins),closed:toKeys(wsClosed),
        pinned:toKeys(pinned),positions,right,binPins,ranks}
    }
    if (keys.has(id)) workspace.right = !railState().hidden
    return {items:items.map(entry),trash,workspace,copies}
  }
  async function flush() {
    while (ready) {
      const values = preferences()
      const prefs = JSON.stringify(values)
      if (prefs!==lastPrefs) {
        await invoke('save_preferences',{values})
        lastPrefs=prefs
        continue
      }
      const changes = collect()
      const key = JSON.stringify(changes)
      if (key===last) return
      revision = await invoke('save_workspace',{revision,changes})
      last = key
    }
  }
  function save() {
    if (!ready) return Promise.resolve(false)
    if (!pending) pending = flush().then(()=>true).catch(error=>{
      toast('工作区未保存 · '+error)
      return false
    }).finally(()=>pending=null)
    return pending
  }
  async function open(boot) {
    try {
      source = await invoke('load_workspace')
      revision = source.revision
      await window.__TAURI__.event.listen('wait-safety',async ({payload})=>{
        await syncSafety()
        if (payload) toast('急停状态未保存 · '+payload)
      })
      await syncSafety()
      boot()
      last = JSON.stringify(collect())
      ready = true
      await deskWindow.onCloseRequested(async event=>{
        event.preventDefault()
        document.activeElement?.blur()
        clearTimeout(wsTimer)
        if (await save()) await deskWindow.destroy()
        else await restoreDemo()
      })
      window.addEventListener('keydown',e=>{
        if (e.ctrlKey && e.key.toLowerCase()==='s') save()
      },true)
      document.addEventListener('visibilitychange',()=>{
        if (document.hidden) save()
      })
    } catch(error) {
      window.alert('无法加载工作区。'+error)
      await deskWindow.destroy()
    }
  }
  async function syncSafety() {
    const safety = await invoke('wait_safety')
    Object.assign(waitSafety,safety)
    di.block = safety.blocked
    waitRefresh()
    if (ready && safety.blocked) stopAll()
    if (ready) island()
  }
  const emergency = ()=>invoke('emergency_wait').catch(e=>toast(String(e)))
  const restoreRuns = ()=>invoke('restore_wait').catch(e=>toast(String(e)))
  function stopWait(i) {
    const state = waitRuns.get(i)
    if (!state) return
    state.cancel = true
    state.label = '停止中'
    waitPaint(i)
    if (state.run) invoke('stop_wait',{run:state.run}).catch(e=>toast(String(e)))
  }
  async function startWait(i) {
    const epoch = waitSafety.epoch
    const state = {label:'准备运行 · 正在保存'}
    waitRuns.set(i,state)
    waitPaint(i)
    try {
      if (svLimit(i) || !await save() || svLimit(i) || svErrors(i).length ||
          JSON.stringify(collect())!==last) throw Error('未保存，已阻止启动')
      if (state.cancel) throw Error('启动已取消')
      const progress = new window.__TAURI__.core.Channel()
      progress.onmessage = ({run,step,ms})=>{
        if (waitRuns.get(i)!==state) return
        state.run = run
        if (state.cancel) return stopWait(i)
        state.label = '真实运行中 · 第 '+step+' 步 · 等待 '+ms+' ms'
        waitPaint(i)
      }
      const record = await invoke('run_wait',{id:keys.get(i),revision,epoch,progress})
      waitDone(i,record)
    } catch(error) {
      waitRuns.delete(i)
      waitResults.set(i,String(error))
      waitPaint(i)
      toast(String(error))
    }
  }
  async function history(i) {
    const before = waitRecords.get(i)
    try {
      const rows = await invoke('wait_history',{id:keys.get(i)})
      if (before!==waitRecords.get(i)) return
      waitRecords.set(i,rows)
      if (id===i && cur().v===3) render()
    } catch(error) {
      toast('无法读取运行记录 · '+error)
    }
  }
  return {open,restore,needsLocal,created,canCopy,copied,save,extensionRow,startWait,stopWait,history,emergency,restoreRuns}
})()
