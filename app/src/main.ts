import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';
import { worker } from './lib/worker.svelte';

if ('__TAURI_INTERNALS__' in window) document.body.classList.add('tauri');

worker.register();

export default mount(App, { target: document.getElementById('app')! });
