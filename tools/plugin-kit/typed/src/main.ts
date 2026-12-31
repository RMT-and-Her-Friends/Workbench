import type {Context} from '../plugin'
import {book,initialBooks} from '../services/books'
import {button,confirmation,element,entryForm,list,notification,settings,table} from '../ui/components'

export function activate(ctx:Context){
  const root=document.querySelector<HTMLElement>('#board')!
  let books=initialBooks()
  const status=notification()
  const activity=element('small')
  const rows=element('div')
  let hideFinished=false
  function render(){
    const visible=books.filter(item=>!hideFinished||!item.finished)
    const entries=visible.map(item=>{
      const toggle=button(item.finished?'恢复':'读完',()=>{
        item.finished=!item.finished
        render()
        document.getElementById(item.id)?.focus()
      })
      toggle.id=item.id
      toggle.ariaLabel=toggle.textContent+'《'+item.title+'》'
      return [item.title,item.finished?'已读':'待读',toggle]
    })
    rows.replaceChildren(table(['书名','状态','操作'],entries),
      element('h2','接下来读'),list(books.filter(item=>!item.finished).slice(0,3).map(item=>item.title)))
  }
  const form=entryForm('书名','加入清单',title=>{
    books.unshift(book(title))
    render()
    status.show('已添加《'+title+'》')
    ctx.notify('已加入阅读清单')
  })
  const clear=confirmation('清理已读','仅移除本次清单中的已读条目。',()=>{
    books=books.filter(item=>!item.finished)
    render()
    status.show('已清理已读条目')
  })
  const board=element('section',form,rows,button('清理已读',()=>clear.showModal()))
  const options=settings('显示设置',{'隐藏已读':false},(_,checked)=>{hideFinished=checked;render()})
  const home=button('清单',()=>select(false))
  const edit=button('设置',()=>select(true))
  function select(showSettings:boolean){
    board.hidden=showSettings
    options.hidden=!showSettings
    home.ariaPressed=String(!showSettings)
    edit.ariaPressed=String(showSettings)
  }
  select(false)
  root.append(element('header',element('h1','阅读清单'),activity,element('nav',home,edit)),
    board,options,status.message,clear)
  render()
  const unsubscribe=ctx.tasks.subscribe(({active})=>{activity.textContent='工作台任务 '+active.length})
  ctx.onDispose(()=>{unsubscribe();clear.close();root.replaceChildren()})
}
