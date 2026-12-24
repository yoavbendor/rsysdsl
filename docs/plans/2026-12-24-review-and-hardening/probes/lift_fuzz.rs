use std::panic::{catch_unwind, AssertUnwindSafe}; use std::time::*; use std::collections::BTreeMap;
fn toks(s:&str)->Vec<String>{let mut v=vec![];let mut c=String::new();let mut k=0;for ch in s.chars(){let n=if ch.is_alphanumeric()||ch=='_'{1}else if ch.is_whitespace(){2}else{3};if n!=k||n==3{if !c.is_empty(){v.push(std::mem::take(&mut c));}}c.push(ch);k=n;}v.push(c);v}
fn main(){
 std::panic::set_hook(Box::new(|_|{}));
 let files:Vec<String>=std::env::args().skip(1).collect(); let mut r:u64=88172645463325252; let mut rnd=move|n:usize|{r^=r<<13;r^=r>>7;r^=r<<17;(r%(n as u64))as usize};
 let src:Vec<Vec<String>>=files.iter().map(|f|toks(&std::fs::read_to_string(f).unwrap())).filter(|t|t.len()<9000).collect();
 let t0=Instant::now();let (mut n,mut okp,mut fix)=(0,0,0);let mut p:BTreeMap<String,(usize,String)>=BTreeMap::new();
 while t0.elapsed()<Duration::from_secs(50){ n+=1; let mut t=src[rnd(src.len())].clone();
  for _ in 0..1+rnd(4){let i=rnd(t.len());match rnd(4){0=>{t.remove(i);}1=>{let x=t[i].clone();t.insert(i,x);}2=>{let j=rnd(t.len());t.swap(i,j);}_=>{let e=(i+1+rnd(12)).min(t.len());t.drain(i..e);}} if t.is_empty(){break}}
  let s=t.concat();
  let mut stage="lift"; 
  let res=catch_unwind(AssertUnwindSafe(||{ let l=sysml_lift::lift_sysml_source("m.sysml",&s); stage="emit"; let e=sysml_emit::emit_model(&l.model); stage="codegen"; let _=sysml_lift::generate_rust_dsl(&l.model,&Default::default()); stage="relift"; let l2=sysml_lift::lift_sysml_source("m.sysml",&e); let e2=sysml_emit::emit_model(&l2.model); (l.unsupported.is_empty(),e==e2,e,e2)}));
  match res{Ok((full,same,e,e2))=>{okp+=1;if same{fix+=1}else if full{let d=e.lines().zip(e2.lines()).find(|(a,b)|a!=b).map(|(a,b)|format!("{} => {}",a.trim(),b.trim())).unwrap_or_default();let k:String="unstable ".to_string()+&d.chars().take(24).collect::<String>();p.entry(k).or_insert((0,d)).0+=1;}}
   Err(e)=>{let m=e.downcast_ref::<String>().cloned().or(e.downcast_ref::<&str>().map(|s|s.to_string())).unwrap_or_default();let k=format!("PANIC {stage} {}",m.chars().take(60).collect::<String>());p.entry(k).or_insert((0,m)).0+=1;}}
 }
 println!("inputs {n} no-panic {okp} emit-stable {fix}"); let mut v:Vec<_>=p.into_iter().collect(); v.sort_by_key(|x|std::cmp::Reverse(x.1.0)); for (k,(c,d)) in v.into_iter().take(25){println!("{c} {k} | {}",d.chars().take(180).collect::<String>());}
}
