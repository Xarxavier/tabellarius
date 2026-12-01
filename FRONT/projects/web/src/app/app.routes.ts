import { Routes } from '@angular/router';

export const routes: Routes = [
  {
    path: '',
    title: 'Tabellarius — Your mail, delivered safely',
    loadComponent: () => import('./pages/landing/landing').then((m) => m.Landing),
  },
  {
    path: 'download',
    title: 'Download · Tabellarius',
    loadComponent: () => import('./pages/download/download').then((m) => m.Download),
  },
  {
    path: 'app',
    title: 'Your account · Tabellarius',
    loadComponent: () => import('./pages/account/account').then((m) => m.Account),
  },
  {
    // Admin only, not linked from the site, noindex.
    path: 'admin/stats',
    title: 'Usage statistics · Tabellarius',
    loadComponent: () => import('./pages/admin-stats/admin-stats').then((m) => m.AdminStats),
  },
  {
    path: '**',
    title: 'Not found · Tabellarius',
    loadComponent: () => import('./pages/not-found/not-found').then((m) => m.NotFound),
  },
];
