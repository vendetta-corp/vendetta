const statuses = { pending: 'pending', in_progress: 'in_progress', completed: 'done' };
const valid = row => row && typeof row.text === 'string' && row.text.length > 0 && Object.values(statuses).includes(row.status);

export class TaskSnapshots {
  constructor() { this.reset(); }
  reset() { this.rows = null; this.kind = null; }
  snapshot() {
    if (this.rows === null) return null;
    const snapshot = { phases: [{ name: this.kind === 'tasks' ? 'Tasks' : 'Todos', items: [...this.rows.values()] }] };
    return new TextEncoder().encode(JSON.stringify(snapshot)).length <= 65536 ? snapshot : null;
  }
  observe(e, result) {
    if (e.agentId !== undefined || result?.deny || result?.isError || !result?.result) return;
    const r = result.result;
    if (e.tool === 'TaskList' || e.tool === 'TodoWrite') {
      const tasks = e.tool === 'TaskList';
      const source = tasks ? r.tasks : r.newTodos;
      if (!Array.isArray(source) || source.length > 256) { this.reset(); return; }
      const rows = new Map();
      for (const [i, row] of source.entries()) {
        if (!row || typeof row !== 'object') { this.reset(); return; }
        const key = tasks ? row.id : String(i);
        const value = { text: tasks ? row.subject : row.content, status: statuses[row.status] };
        if (typeof key !== 'string' || rows.has(key) || !valid(value)) { this.reset(); return; }
        rows.set(key, value);
      }
      this.kind = tasks ? 'tasks' : 'todos';
      this.rows = rows;
    } else if (e.tool === 'TaskCreate') {
      // Creation output omits status. Never manufacture a status from the request.
      this.reset();
    } else if (e.tool === 'TaskUpdate' && r.success) {
      if (this.kind !== 'tasks' || !this.rows) { this.reset(); return; }
      const previous = this.rows.get(r.taskId);
      if (!previous || !Array.isArray(r.updatedFields)) { this.reset(); return; }
      if (r.statusChange?.to === 'deleted') this.rows.delete(r.taskId);
      else {
        // The output confirms status, but does not echo a rewritten subject.
        if (r.updatedFields.includes('subject') || (r.updatedFields.includes('status') && !r.statusChange)) { this.reset(); return; }
        const next = { ...previous, ...(r.statusChange ? { status: statuses[r.statusChange.to] } : {}) };
        if (!valid(next)) { this.reset(); return; }
        this.rows.set(r.taskId, next);
      }
    }
    if (this.rows && this.snapshot() === null) this.reset();
  }
}
