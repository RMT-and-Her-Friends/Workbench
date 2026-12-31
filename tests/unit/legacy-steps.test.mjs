import {test} from 'node:test'
import assert from 'node:assert/strict'
import {convertSteps} from '../../packs/macro/legacy-steps.js'

const tools=Object.entries({
  basic:['wait','random_wait','repeat_count','wait_duration','random_integer','get_current_time'],
  input:['press_key','key_chord','screen_mouse','type_text','click_window','move_mouse'],
  desktop:['write_clipboard','clear_clipboard','focus_window','minimize_window','maximize_window','restore_window',
    'move_window','resize_window','set_window_topmost'],
  interaction:['show_notification'],
}).flatMap(([server,names])=>names.map(rawName=>({
  server,plugin:'rmt-'+server,rawName,definition:'current',
  ...(['repeat_count','wait_duration'].includes(rawName)?{flow:{loop:rawName==='repeat_count',branches:{body:'执行'}}}:{macro:true}),
})))
const sidecar=entries=>({UserSettings:Object.fromEntries(Object.entries(entries).map(([key,data])=>
  [key,JSON.stringify({SerialStr:key,...data})]))})
function convert(source,{meta={},module={},...options}={}){
  let n=0
  return convertSteps({key:'Normal.Module1.Macro2',meta,module,source},{
    ids:new Map(),tools,files:{},uuid:()=>String(++n),...options,
  })
}

test('legacy guide macro preserves click hold, repetition, gap and final delay',()=>{
  const {steps,unsupported}=convert('按键_a_点击_100_10_200,间隔_3000')
  assert.equal(unsupported,0)
  assert.deepEqual(steps.map(s=>s.rawName),['press_key','wait'])
  assert.deepEqual(steps[0].args,{mode:'foreground',backend:'sendinput',key:'A',hold_ms:100,count:10,interval_ms:200})
  assert.equal(steps[0].definition,'current')
  assert.equal(steps[1].args.milliseconds,3000)
})

test('linear graph macros follow explicit edges, including graph bodies nested in loops',()=>{
  const files={
    'graphstartnodefile.toml':sidecar({
      图形开始节点1:{NodeArr:['图形节点3'],EmptyNode:[]},图形开始节点2:{NodeArr:['图形节点2']},
    }),
    'graphnodefile.toml':sidecar({
      图形节点1:{CurCMD:'循环1',NextNodeArr:[]},
      图形节点2:{CurCMD:'按键_A_点击_55',NextNodeArr:['图形节点4']},
      图形节点3:{CurCMD:'间隔_80',NextNodeArr:['图形节点1']},
      图形节点4:{CurCMD:'🚫间隔_1',NextNodeArr:[]},
    }),
    'loopfile.toml':sidecar({循环1:{CondiType:'无',LoopCount:4,LoopBody:'图形开始节点2'}}),
  }
  const snapshot=structuredClone(files)
  const {steps:[group],unsupported}=convert('图形开始节点1',{files})
  assert.equal(unsupported,0)
  assert.equal(group.kind,'group')
  assert.equal(group.body[0].args.milliseconds,80)
  assert.equal(group.body[1].args.count,4)
  const [key,wait]=group.body[1].branches.body[0].body
  assert.equal(key.args.hold_ms,55)
  assert.ok(wait.disabled)
  assert.deepEqual(files,snapshot)
})

test('graph fanout, detached nodes, broken references, cycles and malformed nodes never run the first path',()=>{
  const start={NodeArr:['图形节点1']}
  const a={CurCMD:'按键_X_点击',NextNodeArr:['图形节点2']}
  const b={CurCMD:'间隔_30',NextNodeArr:[]}
  for(const [root,end] of [
    [{...start,EmptyNode:['图形节点3']},b],[{NodeArr:['图形节点1','图形节点3']},b],
    [start,{...b,NextNodeArr:['图形节点1']}],[start,{...b,NextNodeArr:['图形节点4']}],
    [start,{...b,NextNodeArr:['图形节点3','图形节点4']}],[start,{CurCMD:'间隔_10'}],
    [start,{...b,CurCMD:'间隔_3,按键_B_点击'}],[start,{...b,SerialStr:'图形节点5'}],
  ]){
    const files={'graphstartnodefile.ini':sidecar({图形开始节点1:root}),
      'graphnodefile.ini':sidecar({图形节点1:a,图形节点2:end})}
    const {steps,unsupported}=convert('图形开始节点1',{files})
    assert.equal(unsupported,1)
    assert.ok(steps.length===1&&steps[0].disabled&&steps[0].kind==='comment')
    assert.match(steps[0].note,/图形开始节点1/)
  }
})

test('window targets resolve command, macro and module selectors with no foreground fallback',()=>{
  const key={Type:'点击',KeyArr:['Enter'],ClickTime:'75',ClickCount:2,ClickInterval:70}
  const files={'bgkeyfile.ini':sidecar({BGKey1:{...key,FrontStr:'{绑定窗口}'}}),
    'keydatafile.toml':sidecar({按键2:{...key,OperationType:'目标窗口',FrontStr:'{模块窗口绑定}'}}),
    'windowmanagefile.toml':sidecar({
      窗口操作1:{ActionType:'激活窗口',SearchValue:'{宏设置窗口绑定}'},
      窗口管理2:{ActionType:6,SearchValue:'⎖⎖test.exe',PosX:-30,PosY:'120'},
      窗口管理3:{ActionType:'取消置顶',SearchValue:'⎖Edit⎖',MatchMode:'首个'},
    })}
  const result=convert('后台按键_BGKey1,按键2,窗口操作1,窗口管理2,窗口管理3',{
    files,module:{FrontInfo:'原稿⎖Edit⎖note.exe'},meta:{BindWindow:'草稿⎖⎖note.exe'},
  })
  assert.match(result.warnings.join(''),/唯一匹配/)
  const [oldKey,newKey,focus,move,top]=result.steps.filter(s=>s.kind==='tool')
  for(const step of [oldKey,newKey]){
    assert.equal(step.rawName,'press_key')
    assert.equal(step.args.backend,'window_message')
    assert.equal(step.args.mode,'background')
    assert.equal(step.args.hold_ms,75)
    assert.equal(step.args.count,2)
  }
  assert.deepEqual(oldKey.args.window_id,{$window:{titleContains:'草稿',process:'note.exe'}})
  assert.deepEqual(newKey.args.window_id,{$window:{titleContains:'原稿',class:'Edit',process:'note.exe'}})
  assert.equal(focus.rawName,'focus_window')
  assert.deepEqual(focus.args.window_id,oldKey.args.window_id)
  assert.deepEqual(move.args,{window_id:{$window:{process:'test.exe'}},x:-30,y:120})
  assert.deepEqual(top.args,{window_id:{$window:{class:'Edit'}},topmost:false})
})

test('legacy and unified background mouse numbering differs and never falls through to screen input',()=>{
  const binding='⎖⎖editor.exe'
  const legacy={TargetTitle:binding,OperateType:2,MouseType:2,MouseMoveMode:1,PosVarX:10,PosVarY:20,ClickInterval:45}
  const current={WinInfo:binding,OperationType:3,MouseObject:2,ActionType:2,MouseMoveMode:0,Speed:100,PosVarX:10,PosVarY:20}
  const files={
    'bgmousefile.ini':sidecar({
      BGMouse1:legacy,后台鼠标2:{...legacy,MouseMoveMode:2},后台鼠标3:{...current,UnifiedMouse:1,OperationType:'屏幕'},
    }),
    'mmprofile.toml':sidecar({
      鼠标1:current,鼠标2:{...current,MouseMoveMode:1},鼠标3:{...current,Speed:90},鼠标4:{...current,ActionType:1},
    }),
  }
  const {steps}=convert('后台鼠标_BGMouse1,鼠标1,鼠标4,后台鼠标2,后台鼠标3,鼠标2,鼠标3',{files})
  assert.deepEqual(steps.slice(0,3).map(s=>s.rawName),['click_window','click_window','move_mouse'])
  assert.deepEqual(steps.slice(0,2).map(s=>s.args.button),['middle','right'])
  assert.equal(steps[0].args.count,2)
  assert.equal(steps[0].args.interval_ms,45)
  assert.equal(steps[1].args.count,1)
  for(const {args} of steps.slice(0,3)){
    assert.deepEqual(args.window_id,{$window:{process:'editor.exe'}})
    assert.equal(args.mode,'background')
    assert.equal(args.backend,'window_message')
  }
  assert.ok(steps.slice(3).every(s=>s.kind==='comment'&&s.disabled))
})

test('nonportable window commands and background chords never produce executable steps',()=>{
  const SearchValue='文稿⎖⎖note.exe'
  const d={SearchValue,ActionType:'激活窗口'}
  const files={'windowmanagefile.ini':sidecar({
    窗口管理1:{...d,SearchValue:'❖1234'},窗口管理2:{...d,SearchValue:'{绑定窗口}'},
    窗口管理3:{...d,SearchValue:'{title}⎖⎖note.exe'},窗口管理4:{...d,MatchMode:'所有'},
    窗口管理5:{...d,ActionType:'关闭窗口',CloseProcess:true},窗口管理6:{...d,SearchValue:'⎖⎖'},
    窗口管理7:{...d,ActionType:'调整宽高',Width:32768,Height:500},
  }),'bgkeyfile.ini':sidecar({
    后台按键1:{Type:'点击',KeyArr:['Ctrl','A'],FrontStr:SearchValue},
    后台按键2:{Type:'点击',KeyArr:['^a'],FrontStr:SearchValue},
  })}
  const result=convert('窗口管理1,窗口管理2,窗口管理3,窗口管理4,窗口管理5,窗口管理6,窗口管理7,后台按键1,后台按键2',{files})
  assert.ok(result.steps.every(s=>s.kind==='comment'&&s.disabled))
})

test('numbered commands read JSON from the old UserSettings files and keep remarks',()=>{
  const files={
    'keydatafile.toml':sidecar({
      按键1:{OperationType:'屏幕',KeyName:'A',KeyType:'点击',HoldTime:'75',Count:2,IntervalTime:80},
      按键2:{OperationType:'目标窗口',KeyName:'B',Type:'点击'},
    }),
    'intervalfile.toml':sidecar({间隔7:{Type:'固定',Time1:350}}),
    'commentfile.toml':sidecar({注释3:{Content:'RMT 测试'}}),
  }
  const result=convert('按键1_测试,间隔7,注释3',{files,meta:{LoopCount:'2',BindWindow:'{模块窗口绑定}'}})
  assert.equal(result.unsupported,0)
  const [loop]=result.steps
  assert.equal(loop.rawName,'repeat_count')
  assert.equal(loop.args.count,2)
  const [key,wait,comment]=loop.branches.body
  assert.equal(key.args.hold_ms,75)
  assert.equal(key.args.interval_ms,80)
  assert.equal(key.note,'测试')
  assert.equal(wait.args.milliseconds,350)
  assert.equal(comment.note,'RMT 测试')
  const wrongTarget=convert('按键2_目标窗口',{files})
  assert.equal(wrongTarget.unsupported,1)
  assert.equal(wrongTarget.steps[0].kind,'comment')
})

test('legacy hooks run once outside repetitions and disabled steps stay disabled',()=>{
  const {steps,unsupported}=convert('▶间隔_20~30，🚫按键_Enter_点击⫶注释_测试_备注\n⭐按键_^a_3_80',{
    meta:{PreMacro:'间隔_1',PostMacro:'间隔_2',LoopCount:'3'},
  })
  assert.equal(unsupported,0)
  assert.equal(steps[0].body[0].args.milliseconds,1)
  assert.equal(steps[2].body[0].args.milliseconds,2)
  const body=steps[1].branches.body
  assert.deepEqual(body[0].args,{min_ms:20,max_ms:30})
  assert.equal(body[1].disabled,true)
  assert.equal(body[2].note,'测试_备注')
  assert.deepEqual(body[3].args.modifiers,['Ctrl'])
  assert.equal(body[3].args.key,'A')
})

test('system shortcuts rejected by the input plugin are flagged before the first step runs',()=>{
  for(const key of ['Alt⎖Tab','!Del','!Esc','Ctrl⎖Escape']){
    const result=convert('间隔_15,按键_'+key+'_点击')
    assert.equal(result.unsupported,1)
    assert.match(result.warnings[0],/系统快捷键/)
  }
})

test('simple recorded holds are one cancellable action, unmatched holds are left for review',()=>{
  const {steps,unsupported}=convert('按键_Tab_按下,间隔_45,按键_Tab_松开,按键_Tab_按下,按键_Esc_松开')
  assert.equal(unsupported,2)
  assert.equal(steps.length,3)
  assert.equal(steps[0].args.hold_ms,45)
  assert.ok(steps.slice(1).every(s=>s.disabled&&s.kind==='comment'))
})

test('a recorded mouse click cannot borrow coordinates across a wait or a disabled move',()=>{
  const result=convert('移动_10_20_100,按键_LButton_点击_77,移动_40_50_100,间隔_20,按键_RButton_点击_40,🚫移动_12_30_100,按键_MButton_点击')
  assert.equal(result.unsupported,2)
  assert.deepEqual(result.steps[0].args,{action:'click',x:10,y:20,duration_ms:77,button:'left'})
  assert.equal(result.steps.filter(s=>s.args?.action==='click').length,1)
})

test('only absolute instant movement and literal text go to supported tool routes',()=>{
  const files={
    'movedatafile.toml':sidecar({移动1:{PosX:20,PosY:-90,Speed:100,MoveMode:'绝对移动'}}),
    'outputfile.ini':sidecar({输出1:{OutputType:'发送内容',Text:'a,b！'},输出2:{OutputType:7,Text:'文稿'},
      输出3:{OutputType:'发送内容',Text:'你好 {姓名}'},输出4:{OutputType:'粘贴内容',Text:'文稿'}}),
  }
  const {steps,unsupported}=convert('移动_-1_3_100,移动1,输出1,输出2,输出3,输出4,移动_1_2_50,移动_4_5_100_相对移动',{files})
  assert.equal(unsupported,4)
  assert.deepEqual(steps[0].args,{action:'move',x:-1,y:3})
  assert.deepEqual(steps[1].args,{action:'move',x:20,y:-90})
  assert.equal(steps[2].rawName,'type_text')
  assert.equal(steps[2].args.text,'a,b！')
  assert.equal(steps[3].rawName,'write_clipboard')
  assert.ok(steps.slice(4).every(s=>s.disabled))
})

test('fixed loops, shared variable assignment and explicit compare operands retain nesting',()=>{
  const files={
    'loopfile.toml':sidecar({循环1:{CondiType:'无',LoopCount:4,LoopBody:'如果1'}}),
    'comparefile.toml':sidecar({如果1:{ToggleArr:[1,1],NameArr:['{次数}','{总数}'],CompareTypeArr:['变量存在','大于'],
      VariableArr:['',0],LogicalType:'且',TrueMacro:'流程控制_循环-跳出',FalseMacro:'间隔_50'}}),
    'variablefile.toml':sidecar({变量1:{ToggleArr:[1],VariableArr:['总数'],OperaTypeArr:['赋值'],CopyVariableArr:['{次数}']}}),
  }
  const {steps,unsupported,warnings}=convert('变量_次数_2,变量1,循环1',{files})
  assert.equal(unsupported,0)
  assert.match(warnings[0],/共享变量/)
  assert.equal(steps[0].scope,'shared')
  assert.equal(steps[0].value,2)
  assert.deepEqual(steps[1].value,{$var:'共享.次数'})
  const [branch]=steps[2].branches.body
  assert.equal(branch.op,'exists')
  assert.equal(branch.left,'共享.次数')
  assert.deepEqual(branch.extra,[{left:'共享.总数',op:'gt',right:0}])
  assert.equal(branch.then[0].kind,'break')
  assert.equal(branch.else[0].args.milliseconds,50)
})

test('old English resource keys stay separate from numbered Chinese entries',()=>{
  const files={'outputfile.ini':sidecar({
    Output6:{OutputType:7,Text:''},输出6:{OutputType:1,Text:'甲'},
  })}
  const {steps,unsupported}=convert('输出_Output6_旧,输出6,输出_Output7',{files})
  assert.equal(unsupported,1)
  assert.equal(steps[0].rawName,'clear_clipboard')
  assert.equal(steps[0].note,'旧')
  assert.equal(steps[1].args.text,'甲')
  assert.equal(steps[2].disabled,true)
})

test('numbered waits preserve random bounds, long fixed waits and primary silent bubbles only',()=>{
  const wait=(Param2,Param1,RandomMaxMs)=>({WaitType:'等待时间',TimeConfig:{Param2,Param1,RandomMaxMs}})
  const notice={Type:'软件气泡',Text:'已完成',Duration:'1200',BubbleScreen:'主屏',BubbleBeep:'静音'}
  const files={
    'waitfile.toml':sidecar({等待1:wait('毫秒','15000'),等待2:wait('毫秒-随机',12,50),等待3:wait('毫秒-随机',80,10)}),
    'promptfile.toml':sidecar({提示1:notice,提示2:{...notice,BubbleBeep:'信息'},提示3:{...notice,Type:'倒计时'}}),
  }
  const {steps,unsupported}=convert('等待1,等待2,提示1,等待3,提示2,提示3',{files})
  assert.equal(unsupported,3)
  assert.equal(steps[0].rawName,'wait_duration')
  assert.deepEqual(steps[0].args,{amount:15000,unit:'milliseconds'})
  assert.deepEqual(steps[0].branches,{body:[]})
  assert.deepEqual(steps[1].args,{min_ms:12,max_ms:50})
  assert.equal(steps[2].rawName,'show_notification')
  assert.deepEqual(steps[2].args,{text:'已完成',duration_ms:1200,countdown:false,wait:false})
})

test('one-row random integer and current local time publish only the old scalar field',()=>{
  const row={VariableArr:['值'],ToggleArr:[1]}
  const files={'variablefile.toml':sidecar({
    变量1:{...row,OperaTypeArr:['随机数值'],MinVariableArr:['-5'],MaxVariableArr:['9']},
    变量2:{...row,OperaTypeArr:['时间'],CopyVariableArr:['']},
    变量3:{...row,OperaTypeArr:['时间'],CopyVariableArr:['运行时秒']},
    变量4:{...row,OperaTypeArr:['随机数值'],MinVariableArr:['-5.5'],MaxVariableArr:['9.7']},
  })}
  const {steps,unsupported}=convert('变量1,变量2,变量3,变量4',{files})
  assert.equal(unsupported,2)
  const [roll,storeRoll]=steps[0].body,[time,storeTime]=steps[1].body
  assert.deepEqual(roll.args,{min:-5,max:9})
  assert.equal(roll.rawName,'random_integer')
  assert.deepEqual(storeRoll.value,{$var:roll.saveAs+'.value'})
  assert.equal(time.rawName,'get_current_time')
  assert.notEqual(time.saveAs,roll.saveAs)
  assert.deepEqual(storeTime.value,{$var:time.saveAs+'.local'})
  assert.equal(storeTime.scope,'shared')
})

test('screen mouse actions require explicit absolute coordinates and supported action parameters',()=>{
  const base={PosVarX:-20,PosVarY:72,Speed:'100',OperationType:'屏幕',MouseMoveMode:'绝对移动'}
  const click={...base,ActionType:'点击',MouseObject:'右键',ClickTime:'45',ClickCount:1}
  const files={'mmprofile.toml':sidecar({
    鼠标1:click,鼠标2:{...base,ActionType:'向下滚动',MouseObject:'滚轮',ScrollCount:1},
    鼠标3:{...click,OperationType:'前台窗口'},鼠标4:{...click,ClickCount:2},鼠标5:{...click,IsHumanMouse:1},
  })}
  const {steps,unsupported}=convert('鼠标1,鼠标2,鼠标3,鼠标4,鼠标5',{files})
  assert.equal(unsupported,3)
  assert.deepEqual(steps[0].args,{action:'click',button:'right',x:-20,y:72,duration_ms:45})
  assert.deepEqual(steps[1].args,{action:'scroll',axis:'vertical',steps:-1,x:-20,y:72})
})

test('submacro insertion uses unique IDs, never the display index or an extra hook',()=>{
  const key='Normal.Module1.Macro1',ids=new Map([[key,'new1']])
  const files={'submacrofile.toml':sidecar({
    宏操作1:{Serial:key,InsertCount:'2',CallType:'插入到当前宏'},
    宏操作2:{Serial:'-1',Index:1},宏操作3:{Serial:key,CallType:'终止'},
  })}
  const {steps,unsupported}=convert('宏操作1,宏操作2,宏操作3',{ids,files})
  assert.equal(unsupported,2)
  assert.equal(steps[0].branches.body[0].macroId,'new1')
  assert.equal(steps[0].args.count,2)
  assert.equal(convert('宏操作1',{ids,files,rows:[{key,meta:{PreMacro:'间隔_5'}}]}).unsupported,1)
  assert.equal(convert('宏操作1',{ids,files,rows:[{key,module:{Kind:'Panel'}}]}).unsupported,1)
})

test('unsafe settings and untrusted, disabled or mismatched tools require review',()=>{
  for(const tool of [{plugin:'other'},{server:'other'},{external:true},{group:'external'},{blocked:true},{rawName:'run'}]){
    const result=convert('间隔_100',{tools:[{...tools[0],...tool}]})
    assert.equal(result.unsupported,1)
    assert.ok(result.steps[0].disabled)
  }
  for(const meta of [{Forbid:1},{BindWindow:'记事本'},{LoopCount:-1},{StopMacro:'按键_F1_点击'},{Mode:4}])
    assert.ok(convert('间隔_100',{meta}).unsupported)
  for(const module of [{ForbidState:true},{FrontInfo:'标题'},{Kind:'Replace'}])
    assert.ok(convert('间隔_100',{module}).unsupported)
})

test('malformed, unknown, oversized and recursive commands cannot create executable replacements',()=>{
  const files={'loopfile.toml':sidecar({循环1:{LoopCount:1,LoopBody:'循环1,循环1'}}),
    'outputfile.toml':{UserSettings:{输出1:'bad JSON',输出2:'{"SerialStr":"输出1","Text":"test","OutputType":1}'}}}
  const {steps,unsupported}=convert('输出1,输出2,按键999,运行_脚本,间隔_-1,按键_A_点击_5001,循环1',{files})
  assert.equal(unsupported,8)
  assert.ok(steps.slice(0,-1).every(s=>s.disabled&&s.kind==='comment'))
  assert.ok(steps.at(-1).branches.body.every(s=>s.disabled))
  assert.equal(convert('间隔_1,'.repeat(4000)).steps.length,2049)
  assert.equal(convert('间隔_1,'.repeat(110000)).unsupported,1)
  assert.equal(convert('按键_'+'a⎖'.repeat(150000)+'A_点击').unsupported,1)
})
