import { render } from '@solidjs/web';
import './styles/tokens.css';
import './styles/base.css';
import { App } from './app/App';

const root = document.getElementById('root');
if (root) render(() => <App />, root);
