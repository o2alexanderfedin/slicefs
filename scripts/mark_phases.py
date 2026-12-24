from pathlib import Path
import sys
root=Path(sys.argv[1])/'crates'
def mark(name):
    return 'eprintln!("PH {} {:?} '+name+'", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros(), std::thread::current().id()); '
def edit(path, changes):
    p=root/(path+'.rs')
    s=p.read_text()
    for needle,tag in changes:
        assert s.count(needle)==1,(needle,s.count(needle))
        s=s.replace(needle,mark(tag)+needle)
    p.write_text(s)
p=root/'slicefs/src/fuse_callbacks.rs'
s=p.read_text()
i=s.index('fn file_fence(')
j=s.index('fn fsync_request(',i)
k=s.index('reply.ok();',j)
a=s[i:j]
for needle,tag in [('if let Some(log)','fence'),('let _head =','head'),('let _all =','gate'),('if fs.is_shut_down()', 'exclusive'),('match fs.meta().flush_wal()', 'wal'),('serve(fs, || fsync_wal(fs))','small')]:
    assert a.count(needle)==1,needle
    a=a.replace(needle,mark(tag)+needle)
if 'leader.gather' in a:
    a=a.replace('leader.gather', mark('gather')+'leader.gather').replace('return if batch.wait()', 'return if { '+mark('follow')+'batch.wait() }')
p.write_text(s[:i]+a+s[j:k].replace('let wal_fs =',mark('begin')+'let wal_fs =')+mark('end')+s[k:])
edit('slicefs/src/filesystem',[
('let _ = self.content.sync();\n        let cut = self.commit_cut_begin()?;', 'content'),
('let cut = self.commit_cut_begin()?;\n        self.commit_cut_finish(cut)', 'cut'),
('let outcome = self.meta.finish_commit_outcome(cut.prepared)?;', 'tree')])
edit('metadata/src/store',[
('cs.sync().map_err(|e| MetaError::Corrupted(format!("commit: object sync failed:', 'objects'),
('self.injected_fault(CommitFault::BeforePreRootSync)?;', 'pre'),
('wal.commit_head(cut, &cs, chunk_store::ObjectId(commit_key.0), &note)', 'drain')])
edit('storage-engine/src/branch_log',[
('let c = w.commit_with(root, kind, note, Some((self.id, upto.0)), refs)?;', 'publish'),
('self.covered.store(upto.0, Ordering::SeqCst);', 'retire'),
('Ok(c)\n    }\n\n    /// Writes the note', 'installed')])
