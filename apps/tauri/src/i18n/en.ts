import type { Messages } from './types';

export const en: Messages = {
  app: { name: 'Κύριος Χρόνος' },
  titlebar: { minimize: 'Minimize', maximize: 'Maximize', close: 'Close' },
  nav: {
    dashboard: 'Dashboard', tasks: 'Tasks', backups: 'Backups', sync: 'Sync', retention: 'Retention',
    network: 'Network', services: 'Services', history: 'History', logs: 'Logs', settings: 'Settings',
  },
  common: {
    refresh: 'Refresh', save: 'Save', cancel: 'Cancel', delete: 'Delete', edit: 'Edit', create: 'Create',
    search: 'Search…', enabled: 'Active', disabled: 'Disabled', loading: 'Loading…', confirmDelete: 'Delete “{name}”? This cannot be undone.',
  },
  dashboard: {
    totalTasks: 'Total Tasks', active: 'Active', successToday: 'Successes Today', errorsToday: 'Errors Today', recentHistory: 'Recent History',
  },
  tasks: {
    new: 'New Task', editTitle: 'Edit Task', runNow: 'Run now', running: 'Running…',
    emptyTitle: 'No tasks yet', emptyText: 'Create the first one to start scheduling.', next: 'next: {when}',
    name: 'Name', cron: 'Cron expression', script: 'Script or executable', args: 'Arguments', argsHint: 'One per line — each line is passed as a separate argument.',
    workdir: 'Working directory', description: 'Description', timeout: 'Timeout (s)', enabledLabel: 'Enabled',
  },
  cron: {
    everyMinute: 'Every minute', everyNMinutes: 'Every {n} minutes', everyNHours: 'Every {n} hours, at minute {minute}',
    dailyAt: 'Every day at {time}', weeklyAt: '{days} at {time}', monthlyAt: 'Day {day} of every month at {time}', custom: 'Custom: {expression}',
    nextRuns: 'Next runs', days: 'Sun,Mon,Tue,Wed,Thu,Fri,Sat',
  },
  scheduler: {
    thisWindow: 'Scheduler active in this window',
    byService: 'Running in the service',
    byOtherWindow: 'Running in another window',
    starting: 'Scheduler starting…',
  },
  service: {
    title: 'Windows Service',
    intro: 'The service runs tasks even when nobody is logged on. Once installed, this window only configures: the service takes over execution automatically and the window never takes it back while the service is alive.',
    state: 'State', name: 'Service name', pid: 'PID',
    install: 'Install service', uninstall: 'Remove', start: 'Start', stop: 'Stop',
    uacHint: 'Windows will ask for administrator permission.',
    states: { notInstalled: 'Not installed', stopped: 'Stopped', startPending: 'Starting', stopPending: 'Stopping', running: 'Running', other: 'Unknown', unsupported: 'Windows only' },
    elevationDenied: 'Administrator permission was denied.',
    controlFailed: 'The service did not respond to the command. Check logs\\service.log in the data folder.',
    binaryMissing: 'The service executable was not found next to the app.',
    unsupported: 'The service only exists on Windows.',
  },
  legacy: {
    title: 'From the previous version',
    imported: '{tasks} tasks and {history} history runs were brought over from the previous Kyrios Chronos.',
    pending: 'Not run by this version yet: {backup} backup profiles, {sync} sync profiles and {retention} retention profiles. They are kept and will run again once those screens are migrated.',
    nssm: 'Disabled because they already run as their own service (NSSM): {names}.',
    invalidCron: 'Disabled because the cron expression is invalid: {names}.',
  },
  history: { when: 'When', task: 'Task', status: 'Status', duration: 'Duration', message: 'Message', empty: 'No runs recorded.' },
  status: { success: 'Success', error: 'Error', timeout: 'Timed out' },
  soon: {
    title: 'Being migrated',
    text: 'This screen is still being ported from the Electron app. Meanwhile, use the current version for {feature}.',
  },
  error: {
    invalidCron: 'Invalid cron expression.', taskNotFound: 'Task not found.', validation: 'Fill in the required fields.',
    database: 'Database failure.', io: 'Read/write failure.', json: 'Corrupted data.', unknown: 'Unexpected error.',
  },
};
