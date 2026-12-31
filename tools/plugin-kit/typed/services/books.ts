import {nanoid} from 'nanoid'
import titles from '../assets/books.json'

export const book = (title: string) => ({id:nanoid(), title, finished:false})
export const initialBooks = () => titles.map(book)
