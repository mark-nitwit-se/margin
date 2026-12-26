import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';

if ('__TAURI_INTERNALS__' in window) document.body.classList.add('tauri');

export default mount(App, { target: document.getElementById('app')! });
