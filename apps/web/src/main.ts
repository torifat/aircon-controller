import { mount } from 'svelte';

import App from './App.svelte';
import './app.css';

const view =
  location.pathname.replace(/\/$/, '') === '/widget'
    ? (await import('./routes/Widget.svelte')).default
    : App;

mount(view, { target: document.getElementById('app')! });
