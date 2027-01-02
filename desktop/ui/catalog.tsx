import {useInstructions,type Instruction} from './instructions'
import {useEffect,useState} from 'react'
import {useDismissOutside} from './navigation'
import {Gamepad2,Clock3,Layout, Folder,ScanText,Image,Camera,Pipette, MousePointer2,Mouse,Move,Type, Keyboard, Repeat2, Search, Star,Braces,Split,StepForward,CornerDownRight,Play,Square,LogOut,ListPlus} from 'lucide-react'
import type {Step} from './model'

export const catalog={
  extension:{label:'插件指令',section:'插件',aliases:'',icon:Image,value:'',help:'由本地插件提供'},
  pad:{label:'手柄按键',section:'键鼠',aliases:'sb gamepad joystick XInput',icon:Gamepad2,value:'Pad.A',help:'模拟 Xbox 360 手柄按键，需要已有的 ViGEmBus 和前台绑定窗口'},
  press:{label:'按下按键',section:'键鼠',aliases:'axaj press key keyboard',icon:Keyboard,value:'F',help:'向目标窗口发送一次按下和松开'},
  click:{label:'点击鼠标',section:'键鼠',aliases:'djsb click',icon:Mouse,value:'50,50',help:'点击目标窗口客户区坐标'},
  move:{label:'移动鼠标',section:'键鼠',aliases:'ydsb move',icon:MousePointer2,value:'50,50',help:'移动到指定客户区位置'},
  drag:{label:'鼠标拖动',section:'键鼠',aliases:'sbtd drag',icon:Move,value:'50,50',help:'从起点按住并拖到终点'},
  scroll:{label:'滚动鼠标',section:'键鼠',aliases:'gdgl wheel scroll',icon:Mouse,value:'50,50',help:'在指定位置滚动滚轮'},
  text:{label:'输入文本',section:'键鼠',aliases:'srwb type text',icon:Type,value:'',help:'向目标控件输入单行文字'},
  chord:{label:'组合键',section:'键鼠',aliases:'zhj chord',icon:Keyboard,value:'Ctrl+A',help:'前台按下组合键并逆序释放'},
  capture:{label:'截图',section:'识别',aliases:'jt capture',icon:Camera,value:'',help:'保存画面到图片变量'},
  findImage:{label:'查找图片',section:'识别',aliases:'cztp find image 找图',icon:Image,value:'',help:'按模板匹配中心位置或是否命中'},
  findColor:{label:'查找颜色',section:'识别',aliases:'czys color 找色',icon:Pipette,value:'#FF0000',help:'按颜色和色差查找位置'},
  ocr:{label:'识别文字',section:'识别',aliases:'sbwz ocr 取字',icon:ScanText,value:'',help:'使用 Windows OCR 读取画面文字'},
  time:{label:'获取时间',section:'时间',aliases:'time',icon:Clock3,value:'',help:'毫秒时间戳'},
  keyState:{label:'设备状态',section:'键鼠',aliases:'keyState',icon:Keyboard,value:'F',help:'检测键盘、鼠标或手柄是否按下'},
  windowInfo:{label:'窗口信息',section:'窗口',aliases:'windowInfo',icon:Layout,value:'',help:'读取窗口位置和大小'},
  windowExists:{label:'窗口是否存在',section:'窗口',aliases:'windowExists',icon:Layout,value:'',help:'检查绑定窗口是否存在'},
  focusWindow:{label:'激活窗口',section:'窗口',aliases:'focusWindow',icon:Layout,value:'',help:'恢复并切换到目标窗口'},
  moveWindow:{label:'移动窗口',section:'窗口',aliases:'moveWindow',icon:Layout,value:'100,100',help:'窗口左上角屏幕坐标'},
  resizeWindow:{label:'调整窗口大小',section:'窗口',aliases:'resizeWindow',icon:Layout,value:'800,600',help:'设置外框宽高'},
  readClipboard:{label:'读取剪贴板',section:'系统',aliases:'readClipboard',icon:Folder,value:'',help:'读取剪贴板文本'},
  writeClipboard:{label:'写入剪贴板',section:'系统',aliases:'writeClipboard',icon:Folder,value:'',help:'替换剪贴板文本'},
  transform:{label:'处理文本',section:'数据',aliases:'transform',icon:Braces,value:'',help:'去空格、替换和大小写转换'},
  textLength:{label:'文本长度',section:'数据',aliases:'textLength',icon:Braces,value:'',help:'获取字符数'},
  openFile:{label:'打开文件',section:'系统',aliases:'openFile',icon:Folder,value:'',help:'打开本地文档或图片'},
  launchApp:{label:'启动程序',section:'系统',aliases:'launchApp',icon:Folder,value:'',help:'运行本地 exe 文件'},
  notify:{label:'提示消息',section:'系统',aliases:'notify',icon:Folder,value:'执行完成',help:'在工作台内显示一条消息'},
  waitCondition:{label:'等待条件',section:'时间',aliases:'waitCondition',icon:Clock3,value:'=1 == 1',help:'等待变量满足条件'},
  waitWindow:{label:'等待窗口',section:'时间',aliases:'waitWindow',icon:Clock3,value:'',help:'等待绑定窗口出现或消失'},
  waitScreen:{label:'等待画面变化',section:'时间',aliases:'waitScreen',icon:Clock3,value:'',help:'比较目标窗口两次捕获的像素'},
  waitClipboard:{label:'等待剪贴板变化',section:'时间',aliases:'waitClipboard',icon:Clock3,value:'',help:'等待系统剪贴板更新'},
  waitKey:{label:'等待按键',section:'时间',aliases:'waitKey',icon:Clock3,value:'F',help:'等待按键按下或松开'},
  wait:{label:'等待',section:'时间',aliases:'dd ys wait sleep delay 延时',icon:Clock3,value:'500',help:'等待固定时间或表达式计算出的毫秒数'},
  loop:{label:'次数循环',section:'流程',aliases:'csxh repeat loop 循环',icon:Repeat2,value:'3',help:'按指定次数重复一组步骤'},
  group:{label:'分组',section:'流程',aliases:'fz group',icon:Folder,value:'分组',help:'将连续的步骤收纳在一起'},
  set:{label:'设置变量',section:'数据',aliases:'szbl set assign',icon:Braces,value:'0',help:'更新本宏或全局变量'},
  if:{label:'条件判断',section:'流程',aliases:'tjpd if else',icon:Split,value:'=1 == 1',help:'按顺序执行首个满足条件的分支'},
  continue:{label:'跳过本轮',section:'流程',aliases:'tgbl continue',icon:StepForward,value:'',help:'继续最近一层循环的下一轮'},
  call:{label:'插入宏',section:'调用',aliases:'crh call',icon:ListPlus,value:'',help:'等待子宏完成并接收返回值'},
  trigger:{label:'触发自动化',section:'调用',aliases:'cfzdh trigger',icon:Play,value:'',help:'独立运行另一个宏'},
  stop:{label:'停止目标宏',section:'调用',aliases:'tzh stop',icon:Square,value:'',help:'停止指定宏的独立实例'},
  return:{label:'返回',section:'调用',aliases:'fh return',icon:LogOut,value:'',help:'结束本宏并返回输出变量'},
  break:{label:'跳出循环',section:'流程',aliases:'tcxh break',icon:CornerDownRight,value:'',help:'退出最近一层循环'}
}
export type Kind=keyof typeof catalog|Instruction
const base=(Object.keys(catalog) as (keyof typeof catalog)[]).filter(k=>k!=='extension')
export const kindId=(kind:Kind)=>typeof kind==='string'?kind:'plugin.'+kind.id
const definition=(kind:Kind)=>typeof kind==='string'?catalog[kind]:{...kind,icon:Image}
export function stepLabel(step:Step){
  return step.kind==='extension'?step.instructionName??step.instruction??'插件指令':catalog[step.kind].label
}
export function newStep(kind:Kind):Step{
  if(typeof kind!=='string')return {id:crypto.randomUUID(),kind:'extension',value:'',instruction:kind.id,instructionName:kind.label,outputType:kind.output}
  const step:Step={id:crypto.randomUUID(),kind,value:catalog[kind].value}
  if(kind==='chord')step.foreground=true
  if(kind==='drag')step.end='100,80'
  if(kind==='loop'||kind==='group'||kind==='if')step.children=[]
  return step
}
export function matches(kind:Kind,query:string){
  const def=definition(kind)
  return [def.label,def.aliases,def.section].some(v=>v.toLowerCase().includes(query.trim().toLowerCase()))
}
export function QuickAdd({recent,add,cancel}:{recent:Kind[];add:(k:Kind)=>void;cancel:()=>void}){
  const panel=useDismissOutside(cancel)
  const [query,set]=useState('')
  const [index,select]=useState(0)
  const plugins=useInstructions()
  const kinds:Kind[]=[...base,...plugins.entries]
  const current=new Map(kinds.map(k=>[kindId(k),k]))
  const list=[...new Set([...recent,...kinds].map(kindId))].flatMap(id=>{
    const k=current.get(id)
    return k&&matches(k,query)?[k]:[]
  })
  useEffect(()=>{panel.current?.querySelector('button.active')?.scrollIntoView({block:'nearest'})},[index,query])
  return <div className="quick" ref={panel}>
    <div className="row"><Search size={16}/><input autoFocus aria-label="快速添加" placeholder="搜索指令" value={query}
      onChange={e=>{set(e.target.value);select(0)}} onKeyDown={e=>{
        if(e.nativeEvent.isComposing)return
        if(e.key==='Escape')cancel()
        if(!list.length)return
        if(e.key==='Enter')add(list[index]??list[0])
        if(e.key==='ArrowDown'||e.key==='ArrowUp'){
          e.preventDefault();select((index+(e.key==='ArrowUp'?-1:1)+list.length)%list.length)
        }
      }}/></div>
    {!list.length&&<small>没有匹配的指令</small>}
    {list.map((k,i)=>{
      const Icon=definition(k).icon
      return <button key={kindId(k)} className={i===index?'active':''} onClick={()=>add(k)}><Icon/>{definition(k).label}</button>
    })}
  </div>
}

export function Catalog({add,drag,cancel,visible}:{
  add:(k:Kind)=>void;drag:(k?:Kind)=>void;cancel:()=>void;visible:boolean
}){
  const [query,set]=useState('')
  const plugins=useInstructions(visible)
  const kinds:Kind[]=[...base,...plugins.entries]
  const [stars,star]=useState<Record<string,boolean>>({})
  const starred=(k:Kind)=>stars[kindId(k)]??(localStorage.getItem('star.'+kindId(k))==='yes')
  function toggle(k:Kind){
    const next=!starred(k)
    localStorage.setItem('star.'+kindId(k),next?'yes':'no')
    star({...stars,[kindId(k)]:next})
  }
  const sections=['收藏',...new Set(kinds.map(k=>definition(k).section))]
  return <div className="catalog" hidden={!visible}>
    <div className="row"><h3>指令库</h3><button onClick={cancel}>属性</button></div>
    <input aria-label="搜索指令库" placeholder="名称、别名或首字母" value={query} onChange={e=>set(e.target.value)}/>
    {plugins.errors.map(e=><em key={e}>{e}</em>)}
    {sections.map(name=>{
      const list=kinds.filter(k=>matches(k,query)&&(name==='收藏'?starred(k):definition(k).section===name&&!starred(k)))
      return list.length?<details key={name} open><summary>{name}</summary>
        {list.map(k=>{
          const {label,icon:Icon,help}=definition(k)
          const favorite=starred(k)
          return <div className="row" key={kindId(k)}>
            <button className="grow" title={help} draggable onDragStart={e=>{e.dataTransfer.setData('text/plain',label);drag(k)}} onDragEnd={()=>drag()} onClick={()=>add(k)}><Icon/>{label}</button>
            <button title={favorite?'取消收藏':'收藏'} onClick={()=>toggle(k)}><Star fill={favorite?'currentColor':'none'}/></button>
          </div>
        })}
      </details>:null
    })}
    {!kinds.some(k=>matches(k,query))&&<small>没有匹配的指令</small>}
  </div>
}
