use rayon::prelude::*;
use serde::Serialize;
use std::{collections::{HashMap,HashSet},fs::File,io::{self,Read},path::{Path,PathBuf},sync::atomic::{AtomicBool,AtomicUsize,Ordering}};
use walkdir::WalkDir;

#[derive(Clone,Debug,Serialize)]
pub struct Item { pub path: PathBuf, pub bytes:u64 }
#[derive(Clone,Debug,Serialize)]
pub struct Group { pub kind: &'static str, pub items:Vec<Item> }
#[derive(Default,Serialize)]
pub struct Report { pub groups:Vec<Group>,pub errors:usize,pub discovered:usize,pub cancelled:bool }
fn supported(p:&Path)->bool {
    p.extension().and_then(|s|s.to_str()).map(|s|matches!(s.to_ascii_lowercase().as_str(),"jpg"|"jpeg"|"png"|"bmp"|"tiff"|"tif"|"webp"|"gif"|"ico")).unwrap_or(false)
}
pub fn hash(p:&Path)->io::Result<[u8;32]> {
    let mut f=File::open(p)?; let mut h=blake3::Hasher::new(); let mut b=[0u8;65536];
    loop {let n=f.read(&mut b)?; if n==0 {break} h.update(&b[..n]);}
    Ok(*h.finalize().as_bytes())
}
pub fn fingerprint(p:&Path)->Option<u64>{
    let mut reader=image::ImageReader::open(p).ok()?.with_guessed_format().ok()?;
    let mut limits=image::Limits::default(); limits.max_image_width=Some(20000);limits.max_image_height=Some(20000);limits.max_alloc=Some(256*1024*1024);reader.limits(limits);
    let im=reader.decode().ok()?.resize_exact(9,8,image::imageops::FilterType::Triangle).to_luma8();
    let mut h=0; for y in 0..8 {for x in 0..8 {h=(h<<1)|u64::from(im.get_pixel(x,y)[0]>im.get_pixel(x+1,y)[0]);}} Some(h)
}
pub fn scan(roots:&[PathBuf],visual:bool,threshold:u32,cancel:&AtomicBool,progress:&AtomicUsize)->Report{
    let mut report=Report::default();let mut seen=HashSet::new();let mut sizes:HashMap<u64,Vec<Item>>=HashMap::new();
    for root in roots {for e in WalkDir::new(root).follow_links(false){
        if cancel.load(Ordering::Relaxed){report.cancelled=true;return report}
        let e=match e{Ok(e)=>e,Err(_)=>{report.errors+=1;continue}};
        if !e.file_type().is_file()||!supported(e.path()){continue}
        let p=match e.path().canonicalize(){Ok(p)=>p,Err(_)=>{report.errors+=1;continue}};
        if !seen.insert(p.clone()){continue}
        match e.metadata(){Ok(m)=>{sizes.entry(m.len()).or_default().push(Item{path:p,bytes:m.len()});report.discovered+=1},Err(_)=>report.errors+=1}
    }}
    let candidates:Vec<_>=sizes.values().filter(|v|v.len()>1).flatten().collect();
    let results:Vec<_>=candidates.par_iter().filter_map(|i|{
        if cancel.load(Ordering::Relaxed){return None} let h=hash(&i.path);progress.fetch_add(1,Ordering::Relaxed);Some(((*i).clone(),h))
    }).collect();
    let mut exact:HashMap<[u8;32],Vec<Item>>=HashMap::new();
    for (i,h) in results{match h{Ok(h)=>exact.entry(h).or_default().push(i),Err(_)=>report.errors+=1}}
    for mut items in exact.into_values().filter(|v|v.len()>1){items.sort_by(|a,b|a.path.cmp(&b.path));report.groups.push(Group{kind:"Exact",items});}
    if visual && !cancel.load(Ordering::Relaxed){
        let all:Vec<_>=sizes.into_values().flatten().collect();
        let fingerprints:Vec<_>=all.par_iter().filter_map(|i|{
            if cancel.load(Ordering::Relaxed){return None}let h=fingerprint(&i.path);progress.fetch_add(1,Ordering::Relaxed);Some((i.clone(),h))
        }).collect();
        // Nine disjoint bands guarantee a shared band for Hamming distance <= 8.
        let threshold=threshold.min(8);let mut index:HashMap<(u8,u64),Vec<usize>>=HashMap::new();
        let mut reps:Vec<(Item,u64,Vec<Item>)>=Vec::new();
        for (i,h) in fingerprints{
            if cancel.load(Ordering::Relaxed){break}
            let Some(h)=h else{report.errors+=1;continue};
            let mut candidates=HashSet::new();
            for b in 0..9u8{let key=(b,(h>>(b*7))&if b==8{255}else{127});if let Some(v)=index.get(&key){candidates.extend(v.iter().copied());}}
            let best=candidates.into_iter().filter_map(|j|{let d=(reps[j].1^h).count_ones();(d<=threshold).then_some((d,j))}).min();
            if let Some((_,j))=best{reps[j].2.push(i)}else{
                let j=reps.len();for b in 0..9u8{index.entry((b,(h>>(b*7))&if b==8{255}else{127})).or_default().push(j);}reps.push((i.clone(),h,vec![i]));
            }
        }
        for (_,_,items) in reps.into_iter().filter(|r|r.2.len()>1){report.groups.push(Group{kind:"Visual candidate",items});}
    }
    report.cancelled=cancel.load(Ordering::Relaxed);report
}
#[cfg(test)]
mod tests{
use super::*;
#[test] fn exact_groups(){let d=tempfile::tempdir().unwrap();for (n,b) in [("a.png",b"abc"),("b.jpg",b"abc"),("c.png",b"xyz")]{std::fs::write(d.path().join(n),b).unwrap();}
let r=scan(&[d.path().into()],false,0,&AtomicBool::new(false),&AtomicUsize::new(0));assert_eq!(r.groups.len(),1);assert_eq!(r.groups[0].items.len(),2);}
}
