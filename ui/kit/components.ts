// Optional workspace controls. All nodes belong to the isolated document.
export function element<K extends keyof HTMLElementTagNameMap>(tag:K,...children:(Node|string)[]){
  const node=document.createElement(tag)
  node.append(...children)
  return node
}
export function button(label:string,action:()=>void){
  const node=element('button',label)
  node.type='button'
  node.onclick=action
  return node
}
export function entryForm(label:string,submit:string,save:(value:string)=>void){
  const input=element('input')
  input.required=true
  input.maxLength=80
  const form=element('form',element('label',label,input),element('button',submit))
  form.onsubmit=event=>{
    event.preventDefault()
    const value=input.value.trim()
    if(!value)return
    save(value)
    form.reset()
    input.focus()
  }
  return form
}
export const list=(items:string[])=>element('ul',...items.map(item=>element('li',item)))
export function table(headings:string[],rows:(Node|string)[][]){
  const header=element('tr',...headings.map(title=>element('th',title)))
  const body=rows.map(row=>element('tr',...row.map(cell=>element('td',cell))))
  return element('table',element('thead',header),element('tbody',...body))
}
export function settings(title:string,options:Record<string,boolean>,change:(key:string,on:boolean)=>void){
  const page=element('section',element('h2',title))
  for(const [name,checked] of Object.entries(options)){
    const box=element('input')
    box.type='checkbox'
    box.checked=checked
    box.onchange=()=>change(name,box.checked)
    page.append(element('label',box,name))
  }
  return page
}
export function confirmation(title:string,detail:string,accept:()=>void){
  const modal=element('dialog')
  modal.ariaLabel=title
  modal.append(element('h2',title),element('p',detail),
    button('取消',()=>modal.close()),button('确定',()=>{modal.close();accept()}))
  return modal
}
export function notification(){
  const message=element('output')
  message.setAttribute('role','status')
  return {message,show(text:string){message.textContent=text}}
}
