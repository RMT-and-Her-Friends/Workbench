export function activate(ctx){
  const note=document.querySelector('textarea')
  const count=document.querySelector('output')
  const update=()=>{count.textContent=note.value.length+' / 120'}
  note.addEventListener('input',update,{signal:ctx.signal})
  update()
}
