import {legacyWindow} from './legacy-trigger.js'
import {savedDefinition} from './tool-definition.js'

// Old macros store Chinese command names and references to JSON in UserSettings.
// Only the fixed mappings below can select a tool. Never use a source-supplied
// plugin, tool, argument object, expression or executable.
const sources=new Map([
  ['按键','keydatafile'],['间隔','intervalfile'],['移动','movedatafile'],
  ['输出','outputfile'],['变量','variablefile'],['宏操作','submacrofile'],
  ['循环','loopfile'],['如果','comparefile'],['注释','commentfile'],['区块注释','commentfile'],
  ['等待','waitfile'],['提示','promptfile'],['鼠标','mmprofile'],
  ['图形开始节点','graphstartnodefile'],['图形节点','graphnodefile'],
  ['后台按键','bgkeyfile'],['后台鼠标','bgmousefile'],['窗口操作','windowmanagefile'],['窗口管理','windowmanagefile'],
])
const aliases=new Map([
  ['鼠标移动','移动'],['移動','移动'],['滑鼠移動','移动'],['Mouse Move','移动'],['Move','移动'],
  ['間隔','间隔'],['Interval','间隔'],['按鍵','按键'],['Key','按键'],['Var','变量'],
  ['Variable','变量'],['Output','输出'],['Compare','如果'],['Loop','循环'],['SubMacro','宏操作'],
  ['鼠标移动Pro','鼠标'],['移动Pro','鼠标'],['MMPro','鼠标'],
  ['BGKey','后台按键'],['BGMouse','后台鼠标'],['WindowManage','窗口管理'],
])
const oldSerials=new Map([['变量','Variable'],['输出','Output'],['如果','Compare'],['循环','Loop'],
  ['宏操作','SubMacro'],['鼠标','MMPro'],['后台按键','BGKey'],['后台鼠标','BGMouse'],['窗口管理','WindowManage']])
const keys=new Map(Object.entries({
  Enter:'Enter',Space:'Space',Tab:'Tab',Esc:'Escape',Escape:'Escape',Backspace:'Backspace',
  BS:'Backspace',Delete:'Delete',Del:'Delete',Home:'Home',End:'End',Insert:'Insert',Ins:'Insert',
  PgUp:'PageUp',PgDn:'PageDown',Left:'ArrowLeft',Right:'ArrowRight',Up:'ArrowUp',Down:'ArrowDown',
  '-':'Minus','=':'Equal',逗号:'Comma','.':'Period','/':'Slash',';':'Semicolon',"'":'Quote',
  '`':'Backquote','\\':'Backslash','[':'BracketLeft',']':'BracketRight',
}).map(([k,v])=>[k.toLowerCase(),v]))
const comparisons=['gt','ge','eq','le','lt',null,'exists',null,'ne','missing']
const compareNames=['大于','大于等于','等于','小于等于','小于','字符包含','变量存在','正则匹配','不等于','变量不存在']
const foreground={mode:'foreground',backend:'sendinput'}
const background={mode:'background',backend:'window_message'}
const off=v=>[undefined,'',0,'0',false,'false'].includes(v)
const absent=v=>v===undefined||v===''
const object=v=>v&&typeof v==='object'&&!Array.isArray(v)
class Unsupported extends Error {}
function check(ok,reason='参数缺失或格式不受支持'){
  if(!ok)throw new Unsupported(reason)
}
function str(v){
  check(typeof v==='string'&&v.isWellFormed())
  return v
}
function integer(v,min=0,max=1000000){
  check(typeof v==='number'||typeof v==='string'&&/^-?\d+$/.test(v))
  const n=Number(v)
  check(Number.isSafeInteger(n)&&n>=min&&n<=max,'数值超出可转换范围')
  return n
}
const coordinate=v=>integer(v,-2147483648,2147483647)
function variableName(v){
  check(/^[\p{L}_][\p{L}\p{N}_]{0,127}$/u.test(str(v))&&
    !/^(?:运行时|当前|循环次数$|宏循环次数$|句柄ID$|日期文本$|时分秒?文本$|ε)/.test(v),'特殊变量或变量名需要手动核对')
  return v
}
function reference(v){
  const match=/^\{([^{}]+)\}$/.exec(str(v))
  check(match,'需要明确的变量引用')
  return '共享.'+variableName(match[1])
}
function literal(v){
  check(typeof v==='number'||typeof v==='string'&&/^-?\d+(?:\.\d+)?$/.test(v))
  const n=Number(v)
  check(Number.isFinite(n)&&Math.abs(n)<=Number.MAX_SAFE_INTEGER)
  return n
}
function oldValue(v){
  if(typeof v==='number')return literal(v)
  if(/^[\da-f]{6}$/i.test(str(v)))return v // the old resolver treats these as color codes
  if(/^-?\d+(?:\.\d+)?$/.test(v))return literal(v)
  return {$var:v.startsWith('{')?reference(v):'共享.'+variableName(v)}
}
function assignment(v){
  if(typeof v==='number')return literal(v)
  return /[{}]/.test(str(v))?{$var:reference(v)}:v
}
function clickTiming(hold,count,interval){
  const hold_ms=integer(hold,0,5000),times=integer(count,1,32)
  const interval_ms=times===1?0:integer(interval,0,1000)
  check(hold_ms*times+interval_ms*(times-1)<=10000,'单次键鼠动作超过 10 秒')
  return {hold_ms,count:times,interval_ms}
}
function keyArgs(name,hold,count,interval){
  const timing=clickTiming(hold,count,interval)
  const modifiers=[]
  check(str(name).length<=64)
  if(name.includes('⎖')){
    const parts=name.split('⎖')
    name=parts.pop()
    modifiers.push(...parts)
  }else{
    while(/^[!^+]/.test(name)){
      check(modifiers.length<3)
      modifiers.push({'!':'Alt','^':'Ctrl','+':'Shift'}[name[0]])
      name=name.slice(1)
    }
  }
  const key=/^(?:[a-z0-9]|f(?:[1-9]|1\d|2[0-4]))$/i.test(name)?name.toUpperCase():keys.get(name.toLowerCase())
  check(key,'无法可靠转换该键名或鼠标位置')
  if(!modifiers.length)return ['press_key',{...foreground,key,...timing}]
  check(timing.count===1&&new Set(modifiers).size===modifiers.length&&modifiers.every(k=>['Ctrl','Shift','Alt'].includes(k)),
    '组合键的修饰键或次数不受支持')
  check(!(modifiers.includes('Alt')&&['Tab','Escape','Delete'].includes(key))&&
    !(modifiers.includes('Ctrl')&&key==='Escape'),'当前键鼠插件不支持此系统快捷键')
  return ['key_chord',{...foreground,modifiers,key,hold_ms:timing.hold_ms}]
}

// Stored option numbers follow CmdEnumUtil, not the current GUI order.
const option=(v,names)=>names.includes(v)?v:names[integer(v,1,names.length)-1]
function mouseData(d){
  const ActionType=option(d.ActionType??'移动',['移动','移动后单击','移动后双击','A到B拖拽','拖拽','点击',
    '按下','松开','向上滚动','向下滚动','向左滚动','向右滚动'])
  const MouseObject=option(d.MouseObject||'左键',['左键','右键','中键','滚轮','光标'])
  return {...d,ActionType,MouseObject}
}

function mouseArgs(d){
  check([undefined,'','屏幕',1,'1'].includes(d.OperationType)&&[undefined,'屏幕',0,'0'].includes(d.RefMode)
    &&[undefined,'绝对移动',0,'0'].includes(d.MouseMoveMode)&&off(d.IsRelative)&&off(d.IsGameView)
    &&off(d.IsHumanMouse)&&integer(d.Speed,0,100)===100,'仅支持屏幕绝对坐标的瞬移鼠标动作')
  const x=coordinate(d.PosVarX),y=coordinate(d.PosVarY)
  if(d.ActionType==='移动')return {action:'move',x,y}
  if(d.MouseObject==='滚轮'){
    const n=['向上滚动','向下滚动','向右滚动','向左滚动'].indexOf(d.ActionType)
    check(n>=0&&off(d.LegacyWheelAxes)&&integer(d.ScrollCount??1)===1,'仅支持单步滚动')
    return {action:'scroll',x,y,axis:n<2?'vertical':'horizontal',steps:n%2?-1:1}
  }
  const button=new Map([['左键','left'],['中键','middle'],['右键','right']]).get(d.MouseObject||'左键')
  check(button&&['点击','移动后单击'].includes(d.ActionType)&&(absent(d.ClickCount)||integer(d.ClickCount)===1),
    '仅支持指定位置的单次鼠标点击')
  return {action:'click',x,y,button,duration_ms:integer(d.ClickTime??50,0,5000)}
}

// Match SplitMacro's trim set exactly. Avoid retrying a trailing-whitespace
// regexp from every position in a long untrusted instruction.
function trimCommand(text){
  let start=0,end=text.length
  while(start<end&&' \t\r'.includes(text[start]))start++
  while(end>start&&' \t\r'.includes(text[end-1]))end--
  return text.slice(start,end)
}

export function convertSteps(row,{files,tools,uuid,ids,rows}){
  const warnings=[],meta=row.meta??{},module=row.module??{}
  const stack=new Set()
  let unsupported=0,remaining=2048,chars=512*1024,shared=false,windowAction=false
  const node=(kind,fields)=>({kind,id:uuid(),...fields})
  const comment=note=>node('comment',{note})
  function blocked(raw,reason){
    unsupported++
    const source=typeof raw==='string'?raw.slice(0,512).toWellFormed():''
    const note=reason+(source?' · '+source:'')
    warnings.push(note)
    return {...comment(note),disabled:true}
  }
  function tool(server,rawName,args){
    const plugin='rmt-'+server
    const spec=tools.find(t=>t.plugin===plugin&&t.server===server&&t.rawName===rawName)
    // The host marks third-party tools with group="external" on the tool
    // itself. The external flag lives on the corresponding server record.
    check(spec&&!spec.blocked&&!spec.external&&(spec.group===undefined||spec.group===server)&&
      !!spec.flow===['repeat_count','wait_duration'].includes(rawName),
      '预装动作不可用或已被禁止（'+server+'/'+rawName+'）')
    if(args.window_id)windowAction=true
    return node(spec.flow?'flow':'tool',{plugin,server,rawName,args,title:spec.title||rawName,definition:savedDefinition(spec)})
  }
  function repeat(count,body){
    return {...tool('basic','repeat_count',{count:integer(count,1)}),branches:{body}}
  }
  function delay(start,end){
    if(end!==undefined){
      const min_ms=integer(start,1,10000),max_ms=integer(end,min_ms,10000)
      return tool('basic','random_wait',{min_ms,max_ms})
    }
    const ms=integer(start,0,4294967295)
    if(!ms)return comment('间隔 0 毫秒')
    if(ms<=10000)return tool('basic','wait',{milliseconds:ms})
    return {...tool('basic','wait_duration',{amount:ms,unit:'milliseconds'}),branches:{body:[]}}
  }
  function read(name,number,original){
    const file=sources.get(name)
    check(file,'暂不支持此编号指令')
    const settings=(files[file+'.toml']??files[file+'.ini'])?.UserSettings
    const serial=name+number
    // 1.0.9 stored 输出_Output7 and 输出7 as distinct resources.
    const raw=/^[A-Za-z]+\d+$/.test(original)?settings?.[original]:settings?.[serial]??settings?.[original]
    check(typeof raw==='string','缺少 '+file+' 中的配置 '+serial)
    check(raw.length<=131072&&(chars-=raw.length)>=0,'配置或展开内容过大')
    let data
    try{data=JSON.parse(raw)}catch{throw new Unsupported('指令配置不是有效 JSON')}
    check(object(data)&&[undefined,'',serial,original].includes(data.SerialStr),'指令配置与序号不匹配')
    check(data.ErrMode===undefined||data.ErrMode==='stop','旧错误处理规则需重新设置')
    return data
  }
  function variable(name,value,op='set'){
    shared=true
    return node('variable',{scope:'shared',name:variableName(name),op,...(op==='set'?{value}:{})})
  }
  function windowTarget(binding){
    let value=binding
    if(['{宏设置窗口绑定}','{绑定窗口}'].includes(value))value=meta.BindWindow||'{模块窗口绑定}'
    if(value==='{模块窗口绑定}')value=module.FrontInfo
    const selector=legacyWindow(value)
    check(selector,'旧窗口条件缺失，或使用了临时句柄、变量或无法还原的条件')
    return {window_id:{$window:selector}}
  }
  function backgroundKey(d){
    check(['点击',3,'3'].includes(d.Type)&&Array.isArray(d.KeyArr)&&d.KeyArr.length===1,
      '后台按键只支持单键点击，不能改为前台组合键')
    const [name,args]=keyArgs(d.KeyArr[0],d.ClickTime??100,d.ClickCount??1,d.ClickInterval??100)
    check(name==='press_key','后台组合键需手动处理')
    return tool('input',name,{...args,...windowTarget(d.FrontStr),...background})
  }
  function backgroundMouse(d,unified){
    // The older BGMouseData uses one-based movement modes and reverses
    // right/middle button numbers relative to the unified MMProData.
    const modes=unified?['绝对移动',0,'0']:['绝对移动',1,'1']
    check(modes.includes(d.MouseMoveMode)&&off(d.NoMove)&&off(d.IsRelative)&&off(d.IsGameView)&&off(d.IsHumanMouse),
      '后台鼠标仅支持客户区绝对坐标')
    const button=unified?d.MouseObject:option(d.MouseType,['左键','中键','右键','滚轮','光标'])
    const action=unified?d.ActionType:button==='光标'?'移动':option(d.OperateType,['点击','双击','按下','松开','移动'])
    const instant=unified?[1,'1',true].includes(d.LegacyBGInstant):off(d.UseMouseSpeed)
    check(button!=='滚轮'&&(instant&&action!=='移动'||integer(d.Speed,0,100)===100),
      '后台滚轮或非瞬移的鼠标动作需手动处理')
    const x=integer(d.PosVarX,0,32767),y=integer(d.PosVarY,0,32767)
    const args={...windowTarget(unified?d.WinInfo:d.TargetTitle),...background,x,y}
    if(action==='移动')return tool('input','move_mouse',{...args,relative:false,duration_ms:0})
    check(['点击','双击','移动后单击','移动后双击'].includes(action)&&button!=='光标','仅支持后台点击或移动')
    const count=d.ClickCount??(action.endsWith('双击')?2:1)
    return tool('input','click_window',{...args,button:{左键:'left',中键:'middle',右键:'right'}[button],
      ...clickTiming(d.ClickTime??50,count,d.ClickInterval??0)})
  }
  function windowOperation(d){
    check(d&&[undefined,'首个'].includes(d.MatchMode)&&off(d.CloseProcess),
      '多窗口、按顺序筛选或结束进程需手动处理')
    const args=windowTarget(d.SearchValue)
    const action=option(d.ActionType==='调整大小'?'调整宽高':d.ActionType,
      ['激活窗口','最大化窗口','最小化窗口','还原窗口','关闭窗口','移动窗口','调整宽高','置顶窗口','取消置顶'])
    switch(action){
      case '激活窗口':return tool('desktop','focus_window',args)
      case '最大化窗口':return tool('desktop','maximize_window',args)
      case '最小化窗口':return tool('desktop','minimize_window',args)
      case '还原窗口':return tool('desktop','restore_window',args)
      case '移动窗口':return tool('desktop','move_window',{...args,
        x:integer(d.PosX,-32768,32767),y:integer(d.PosY,-32768,32767)})
      case '调整宽高':
        return tool('desktop','resize_window',{...args,
        width:integer(d.Width,1,32767),height:integer(d.Height,1,32767)})
      case '置顶窗口':
      case '取消置顶':return tool('desktop','set_window_topmost',{...args,topmost:action==='置顶窗口'})
      default:throw new Unsupported('该窗口操作需手动处理')
    }
  }
  // Validate the entire path before converting any of it. Graph successors
  // can run concurrently in RMT, so silently taking the first edge loses work.
  function graph(d,inLoop){
    check(d&&Array.isArray(d.NodeArr)&&d.NodeArr.length,'图形宏缺少入口')
    check(d.EmptyNode===undefined||Array.isArray(d.EmptyNode)&&!d.EmptyNode.length,
      '图形宏含未连接的节点，请在旧版核对后导出')
    const path=new Set(),commands=[]
    let edges=d.NodeArr
    while(edges.length){
      check(edges.length===1,'图形宏有并行分支，不能按顺序执行')
      const id=str(edges[0]),match=/^图形节点(\d+)$/.exec(id)
      check(match&&id.length<=128,'图形宏存在无效的节点编号')
      check(!path.has(id),'图形宏的连线形成环路')
      check(path.size<remaining,'图形宏超过剩余指令数限制')
      path.add(id)
      const current=read('图形节点',match[1],id)
      const cmd=trimCommand(str(current.CurCMD))
      check(cmd&&!/[,，\n⫶]/.test(cmd),'图形节点必须包含一条完整指令')
      commands.push(cmd)
      edges=current.NextNodeArr
      check(Array.isArray(edges),'图形宏缺少后继列表')
    }
    return node('group',{title:'图形宏',body:parse(commands.join(','),inLoop)})
  }
  function generated(name,producer,field){
    producer.saveAs='取值_'+producer.id
    const write=variable(name,{$var:producer.saveAs+'.'+field})
    return node('group',{title:producer.title+'并写入共享变量',body:[producer,write]})
  }
  function enabledRows(d){
    check(Array.isArray(d.ToggleArr)&&d.ToggleArr.length<=64)
    const selected=[]
    d.ToggleArr.forEach((v,i)=>{
      if([1,true,'1'].includes(v))selected.push(i)
      else check(off(v))
    })
    check(selected.length)
    return selected
  }
  function condition(d){
    check(Array.isArray(d.NameArr)&&Array.isArray(d.CompareTypeArr)&&Array.isArray(d.VariableArr))
    check(off(d.SaveToggle)&&[d.TrueControlType,d.FalseControlType].every(v=>absent(v)||v==='无'),
      '条件结果保存或旧分支控制需手动转换')
    const terms=enabledRows(d).map(i=>{
      const left=reference(d.NameArr?.[i]),kind=d.CompareTypeArr?.[i]
      const op=comparisons[compareNames.includes(kind)?compareNames.indexOf(kind):integer(kind,1,10)-1]
      check(op,'旧版正则及文本包含规则需复核')
      if(op==='exists'||op==='missing')return {left,op,right:null}
      const v=d.VariableArr?.[i]
      const right=typeof v==='string'&&v.startsWith('{')?{$var:reference(v)}:
        typeof v==='string'&&!/^-?\d+(?:\.\d+)?$/.test(v)?str(v):literal(v)
      check(['eq','ne'].includes(op)||typeof right!=='string','大小判断需要数字')
      return {left,op,right}
    })
    check([undefined,'且','或',1,2,'1','2'].includes(d.LogicalType))
    shared=true
    return {...terms[0],extra:terms.slice(1),join:['或',2,'2'].includes(d.LogicalType)?'any':'all'}
  }
  function call(d){
    check([undefined,'插入到当前宏',1,'1'].includes(d.CallType),'仅支持按目标 ID 同步插入子宏')
    const kind=d.MacroType??'触发宏'
    const types=['当前宏','按键宏','字串宏','轮盘宏','定时宏','宏','触发宏','手势宏','语音宏','网络宏','浮窗宏']
    const type=types.includes(kind)||['菜单宏','界面宏'].includes(kind)?kind:types[integer(kind,2,11)-1]
    check(type!=='当前宏','不能调用自身')
    const expected=['轮盘宏','菜单宏'].includes(type)?'Wheel':['浮窗宏','界面宏'].includes(type)?'Panel':'Trigger'
    const serial=str(d.Serial),macroId=ids.get(serial)
    check(serial&&serial!=='-1'&&macroId&&macroId!==ids.get(row.key),'找不到唯一子宏或引用了自身')
    // Old insertion executes the callee's body in the caller, without its hooks.
    const other=rows?.find(r=>ids.get(r.key)===macroId)
    check(!rows||other,'子宏标识存在冲突')
    if(other){
      const fallback=other.key.startsWith('Menu.')?'Wheel':other.key.startsWith('UI.')?'Panel':'Trigger'
      check((other.module?.Kind||fallback)===expected,'子宏的模块类型与旧设置不一致')
    }
    const target=other?.meta
    check(!target||absent(target.PreMacro)&&absent(target.PostMacro)&&[undefined,1,'1'].includes(target.LoopCount),
      '旧子宏只插入正文，目标的钩子或循环需单独处理')
    const count=integer(d.InsertCount??1,0)
    if(!count)return comment('调用次数为 0 · '+serial)
    const child=node('call',{macroId,mode:'sync',args:{}})
    return count===1?child:repeat(count,[child])
  }
  function convert(name,p,d,inLoop){
    switch(name){
      case '图形开始节点':return graph(d,inLoop)
      case '窗口管理':
      case '窗口操作':return windowOperation(d)
      case '后台按键':check(d);return backgroundKey(d)
      case '等待': {
        const cfg=d?.TimeConfig
        check(d?.WaitType==='等待时间'&&object(cfg),'仅支持等待固定或随机毫秒数')
        if(cfg.Param2==='毫秒')return delay(cfg.Param1)
        check(cfg.Param2==='毫秒-随机'&&integer(cfg.RandomMaxMs)>integer(cfg.Param1),
          '等待时间格式或随机范围不受支持')
        return delay(cfg.Param1,cfg.RandomMaxMs)
      }
      case '提示': {
        check(d?.Type==='软件气泡'&&d.BubbleScreen==='主屏'&&d.BubbleBeep==='静音',
          '目前仅支持主屏静音气泡，倒计时位置和结束动作需手动处理')
        const text=str(d.Text)
        check(text.trim()&&[...text].length<=100&&!/[{}\p{Cc}\u200b-\u200f\u2028-\u202e\u2066-\u2069\ufeff]/u.test(text),
          '通知文本为空、超长或含替换标记')
        return tool('interaction','show_notification',{text,duration_ms:integer(d.Duration,500,30000),countdown:false,wait:false})
      }
      case '后台鼠标':
      case '鼠标': {
        check(d)
        if(name==='后台鼠标'&&off(d.UnifiedMouse))return backgroundMouse(d,false)
        const mouse=mouseData(d)
        if(['后台窗口',3,'3'].includes(d.OperationType))return backgroundMouse(mouse,true)
        check(name==='鼠标','旧后台动作的目标窗口不明确')
        return tool('input','screen_mouse',mouseArgs(mouse))
      }
      case '间隔': {
        if(d){
          check(['固定','随机',1,2,'1','2'].includes(d.Type))
          if(['随机',2,'2'].includes(d.Type)){
            check(d.Time2!==undefined)
            return delay(d.Time1,d.Time2)
          }
          return delay(d.Time1)
        }
        const parts=str(p[0]).split('~')
        check(parts.length<=2)
        const step=delay(...parts)
        if(p.length>1)step.note=p.slice(1).join('_')
        return step
      }
      case '按键': {
        if(d?.OperationType==='目标窗口')return backgroundKey(d)
        check(!d||[undefined,'屏幕'].includes(d.OperationType)&&off(d.IsAxis),'目标窗口按键或手柄轴需手动转换')
        const [key,type,hold=100,count=1,interval=0]=d?[d.KeyName,d.KeyType,d.HoldTime,d.Count,d.IntervalTime]:p
        check((d||p.length<=5)&&['点击','點擊','Click',3,'3'].includes(type),'按下与松开需配对，或键盘动作不受支持')
        return tool('input',...keyArgs(key,hold,count,interval))
      }
      case '移动': {
        const [x,y,speed=90,mode=0]=d?[d.PosX,d.PosY,d.Speed,d.MoveMode]:p
        check((d||p.length<=4)&&[0,'0','绝对移动','絕對移動','Absolute','Absolute Move'].includes(mode),
          '相对移动或游戏视角不能换成屏幕绝对坐标')
        check(integer(speed,0,100)===100,'屏幕移动仅支持瞬移，原速度需复核')
        return tool('input','screen_mouse',{action:'move',x:coordinate(x),y:coordinate(y)})
      }
      case '注释':return comment(d?str(d.Content):p.join('_'))
      case '流程控制':
        check(!d&&inLoop&&p.length<=2&&[undefined,'','1'].includes(p[1])&&['循环-跳出','循环-下一轮'].includes(p[0]),
          '仅支持当前循环的跳出或下一轮')
        return node(p[0]==='循环-跳出'?'break':'continue')
      case '变量': {
        if(!d)return variable(p[0],oldValue(p.slice(1).join('_')))
        const indexes=enabledRows(d)
        check(indexes.length===1&&off(d.IsIgnoreExist),'多项原子赋值或保留已有值需手动转换')
        check(Array.isArray(d.VariableArr)&&Array.isArray(d.OperaTypeArr))
        const i=indexes[0],name=d.VariableArr[i],op=d.OperaTypeArr[i]
        if(['删除',6,'6'].includes(op))return variable(name,undefined,'delete')
        if(['随机数值','随机',2,'2'].includes(op)){
          check(Array.isArray(d.MinVariableArr)&&Array.isArray(d.MaxVariableArr))
          const min=integer(d.MinVariableArr[i],Number.MIN_SAFE_INTEGER,Number.MAX_SAFE_INTEGER)
          const max=integer(d.MaxVariableArr[i],min,Number.MAX_SAFE_INTEGER)
          return generated(name,tool('basic','random_integer',{min,max}),'value')
        }
        check(Array.isArray(d.CopyVariableArr))
        const v=d.CopyVariableArr[i]
        if(['时间',5,7,'5','7'].includes(op)&&v==='')return generated(name,tool('basic','get_current_time',{}),'local')
        if(['数值',1,'1'].includes(op))return variable(name,oldValue(v))
        if(['字符',3,'3'].includes(op))return variable(name,str(v))
        check(op==='赋值','变量来源需要手动处理')
        return variable(name,assignment(v))
      }
      case '输出': {
        check(d)
        const text=str(d.Text)
        check(!/[{}\0]/.test(text),'输出含变量替换或无效字符')
        if(['字符变量',8,'8'].includes(d.OutputType))return variable(d.VariableName,text)
        if(['复制到剪切板',7,'7'].includes(d.OutputType)){
          check([...text].length<=4096)
          return text?tool('desktop','write_clipboard',{text}):tool('desktop','clear_clipboard',{})
        }
        check(['发送内容',1,'1'].includes(d.OutputType),'非直接发送的输出方式需手动转换')
        check(text&&[...text].length<=512&&!/[\p{Cc}\u2028-\u202e\u2066-\u2069]/u.test(text),'文本超长或包含控制字符')
        return tool('input','type_text',{...foreground,text})
      }
      case '宏操作':check(d);return call(d)
      case '区块注释':
        check(d)
        return node('group',{title:str(d.Title??'').trim()||'区块注释',note:str(d.Description??''),body:parse(d.BodyMacro,inLoop)})
      case '循环':
        check(d&&[undefined,'无',1,'1'].includes(d.CondiType),'仅支持固定次数循环')
        return repeat(integer(d.LoopCount,1),parse(d.LoopBody,true))
      case '如果':
        check(d)
        return node('if',{...condition(d),then:parse(d.TrueMacro,inLoop),else:parse(d.FalseMacro,inLoop)})
      default:throw new Unsupported('暂不支持此指令')
    }
  }
  function command(raw,inLoop){
    const disabled=raw.startsWith('🚫')
    const clean=raw.replace(/^(?:🚫|▶|⭐)+/u,'')
    check(disabled||!raw.includes('🚫'),'禁用标记的位置不明确')
    check(!/[🚫▶⭐|]/u.test(clean),'指令含未识别的标记或旧错误处理设置')
    const [head,...p]=clean.split('_')
    const [,type,suffix]=/^([^\d]+)(\d*)$/.exec(head)??[]
    const name=aliases.get(type)??type
    const legacy=!suffix&&/^([A-Za-z]+)(\d+)$/.exec(p[0])
    const separate=legacy&&oldSerials.get(name)===legacy[1]
    const number=separate?legacy[2]:suffix
    const serial=name+number
    check(!stack.has(serial)&&stack.size<12,'指令递归引用或嵌套超过 12 层')
    const data=number?read(name,number,separate?p.shift():head):null
    stack.add(serial)
    try{
      const step=convert(name,p,data,inLoop)
      if(disabled)step.disabled=true
      if(data&&p.length&&step.kind!=='comment')step.note=[step.note,p.join('_')].filter(Boolean).join('\n')
      return step
    }finally{stack.delete(serial)}
  }
  function parse(source,inLoop=false){
    check(typeof source==='string'&&(chars-=source.length)>=0,'指令内容缺失或展开后过大')
    const result=[],commands=source.split(/[,，\n⫶]/).map(trimCommand).filter(Boolean)
    for(let i=0;i<commands.length;i++){
      const raw=commands[i]
      if(--remaining<0){
        result.push(blocked(raw,'指令超过 2048 条，未继续展开'))
        break
      }
      try{
        // A recorded single click needs its explicit, adjacent instant move.
        // Never carry a position across a wait, window switch or branch.
        const move=/^(?:移动|鼠标移动)_(-?\d+)_(-?\d+)_100$/.exec(raw)
        const click=move&&/^按键_([LRM])Button_点击(?:_(\d+))?$/.exec(commands[i+1])
        if(click&&remaining>=1){
          const button={L:'left',R:'right',M:'middle'}[click[1]]
          const x=coordinate(move[1]),y=coordinate(move[2]),duration_ms=integer(click[2]??100,0,5000)
          result.push(tool('input','screen_mouse',{action:'click',button,x,y,duration_ms}))
          remaining--
          i++
          continue
        }
        // A press owned by a single tool can be safely released on cancellation.
        const down=/^按键_([^_]+)_按下$/.exec(raw)
        const hold=down&&/^间隔_(\d+)$/.exec(commands[i+1])
        if(hold&&commands[i+2]==='按键_'+down[1]+'_松开'&&Number(hold[1])<=5000&&remaining>=2){
          result.push(tool('input',...keyArgs(down[1],hold[1],1,0)))
          remaining-=2
          i+=2
        }else result.push(command(str(raw),inLoop))
      }catch(error){
        if(!(error instanceof Unsupported))throw error
        result.push(blocked(raw,error.message))
      }
    }
    return result
  }
  const steps=[]
  if(!off(meta.Forbid)||!off(module.ForbidState))steps.push(blocked('','原宏或所属模块已禁用'))
  if(!absent(module.FrontInfo))
    steps.push(blocked(module.FrontInfo,'模块的前台限制无法应用到手动运行或运行途中，请检查窗口条件'))
  if(![undefined,'','{模块窗口绑定}','{所有窗口}'].includes(meta.BindWindow)&&!legacyWindow(meta.BindWindow))
    steps.push(blocked(meta.BindWindow,'原窗口绑定需要重新设置'))
  if(![undefined,'',1,'1','AHK Send'].includes(meta.Mode))
    steps.push(blocked('','原键鼠输入方式需要重新设置'))
  if(['StartTipSound','EndTipSound','StopTipSound'].some(k=>![undefined,'',1,'1','无'].includes(meta[k]))||
    !absent(meta.TipSoundRules))steps.push(blocked('','旧提示音规则需要重新设置'))
  if(!absent(meta.Breakpoints))warnings.push('旧调试断点未导入')
  if(!absent(meta.StopMacro))steps.push(blocked(meta.StopMacro,'终止钩子需手动处理'))
  if(module.Kind==='Replace'||row.symbol==='Replace'||row.key.startsWith('Replace.')){
    steps.push(blocked(row.source,'按键替换不能转换为普通宏'))
  }else{
    try{
      if(!absent(meta.PreMacro))steps.push(node('group',{title:'执行前',body:parse(meta.PreMacro)}))
      const once=[undefined,1,'1'].includes(meta.LoopCount)
      const body=parse(row.source,!once)
      if(once)steps.push(...body)
      else{
        try{steps.push(repeat(meta.LoopCount,body))}
        catch(error){
          if(!(error instanceof Unsupported))throw error
          steps.push(blocked('','宏循环次数或循环动作无法还原'),node('group',{title:'原循环正文',disabled:true,body}))
        }
      }
      if(!absent(meta.PostMacro))steps.push(node('group',{title:'正常结束后',body:parse(meta.PostMacro)}))
    }catch(error){
      if(!(error instanceof Unsupported))throw error
      steps.push(blocked(row.source,error.message))
    }
  }
  if(windowAction){
    unsupported++
    warnings.push('已还原窗口条件。旧版可操作首个或全部匹配窗口，工作台要求唯一匹配，请核对目标后再启用。')
  }
  if(shared)warnings.push('旧变量已转为共享变量，同一批导入的宏使用相同的变量名。')
  return {steps,warnings,unsupported}
}
