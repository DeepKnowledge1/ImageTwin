#![cfg_attr(not(debug_assertions),windows_subsystem="windows")]
use eframe::egui;
use imagetwin::{Report,scan,hash};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,AtomicUsize,Ordering},mpsc},collections::HashMap};
#[derive(Default)]
struct App{
 roots:Vec<PathBuf>,visual:bool,threshold:u32,report:Option<Report>,rx:Option<mpsc::Receiver<Report>>,cancel:Arc<AtomicBool>,progress:Arc<AtomicUsize>,selected:Option<(usize,usize)>,textures:HashMap<PathBuf,egui::TextureHandle>,status:String,confirm:bool
}
impl eframe::App for App{
 fn update(&mut self,ctx:&egui::Context,_:&mut eframe::Frame){
 if let Some(rx)=&self.rx{match rx.try_recv(){Ok(r)=>{self.report=Some(r);self.rx=None;},Err(mpsc::TryRecvError::Disconnected)=>{self.rx=None;self.status="Worker disconnected".into();},_=>{ctx.request_repaint_after(std::time::Duration::from_millis(150));}}}
 egui::TopBottomPanel::top("header").show(ctx,|ui|{
 ui.heading("ImageTwin");ui.label("Local image discovery • Exact and visual duplicates");
 ui.horizontal(|ui|{
 if ui.add_enabled(self.rx.is_none(),egui::Button::new("Add folders")).clicked(){if let Some(p)=rfd::FileDialog::new().pick_folders(){self.roots.extend(p);}}
 if ui.add_enabled(self.rx.is_none(),egui::Button::new("Clear folders")).clicked(){self.roots.clear();}
 if ui.add_enabled(self.rx.is_none()&&!self.roots.is_empty(),egui::Button::new("Start scan")).clicked(){
 let roots=self.roots.clone();let visual=self.visual;let t=self.threshold;self.cancel=Arc::new(AtomicBool::new(false));self.progress=Arc::new(AtomicUsize::new(0));let c=self.cancel.clone();let p=self.progress.clone();let (tx,rx)=mpsc::channel();self.rx=Some(rx);self.report=None;self.selected=None;self.textures.clear();self.confirm=false;
 std::thread::spawn(move||{let _=tx.send(scan(&roots,visual,t,&c,&p));});
 }
 if ui.add_enabled(self.rx.is_some(),egui::Button::new("Cancel")).clicked(){self.cancel.store(true,Ordering::Relaxed);}
 });
 ui.checkbox(&mut self.visual,"Include visual candidates");ui.add(egui::Slider::new(&mut self.threshold,0..=8).text("Hamming distance"));
 for p in &self.roots{ui.label(p.display().to_string());}
 if self.rx.is_some(){ui.spinner();ui.label(format!("Processed operations: {}",self.progress.load(Ordering::Relaxed)));}
 });
 egui::CentralPanel::default().show(ctx,|ui|{
 ui.label(&self.status);
 if let Some(r)=&self.report{
 ui.heading(format!("{} groups · {} files · {} errors",r.groups.len(),r.discovered,r.errors));if r.cancelled{ui.label("Partial scan: cancelled");}
 egui::ScrollArea::vertical().max_height(280.0).show_rows(ui,24.0,r.groups.len(),|ui,range|{for g in range{let group=&r.groups[g];if ui.selectable_label(self.selected.map(|s|s.0)==Some(g),format!("{} · {} images · {}",group.kind,group.items.len(),group.items[0].path.display())).clicked(){self.selected=Some((g,0));self.textures.clear();self.confirm=false;}}});
 if let Some((g,i))=self.selected{
 let group=&r.groups[g];ui.separator();ui.label("Review each candidate before removing anything.");
 egui::ComboBox::from_id_salt("candidate").selected_text(format!("Image {}",i+1)).show_ui(ui,|ui|{for j in 0..group.items.len(){if ui.selectable_label(i==j,format!("{}: {}",j+1,group.items[j].path.display())).clicked(){self.selected=Some((g,j));self.confirm=false;self.textures.clear();}}});
 ui.horizontal(|ui|{for j in [0,i]{let item=&group.items[j];ui.vertical(|ui|{ui.label(format!("{} bytes",item.bytes));ui.label(item.path.file_name().unwrap_or_default().to_string_lossy());if !self.textures.contains_key(&item.path){if let Ok(im)=image::open(&item.path){let im=im.thumbnail(320,240).to_rgba8();let color=egui::ColorImage::from_rgba_unmultiplied([im.width() as usize,im.height() as usize],im.as_raw());self.textures.insert(item.path.clone(),ctx.load_texture(item.path.display().to_string(),color,Default::default()));}}if let Some(t)=self.textures.get(&item.path){ui.image(t);}});}});
 if i!=0 && group.kind=="Exact" && !r.cancelled{
 ui.checkbox(&mut self.confirm,"I confirm moving this exact duplicate to the Recycle Bin");
 if ui.add_enabled(self.confirm,egui::Button::new("Recycle selected image")).clicked(){
 let a=&group.items[0].path;let b=&group.items[i].path;
 self.status=match (hash(a),hash(b)){(Ok(x),Ok(y)) if x==y=>match trash::delete(b){Ok(())=>"Moved to Recycle Bin. Rescan to refresh.".into(),Err(e)=>e.to_string()},_=>"Files changed or cannot be verified; nothing removed.".into()};self.confirm=false;
 }
 }
 }
 }
 });
 }
}
fn main()->eframe::Result<()>{
 eframe::run_native("ImageTwin",eframe::NativeOptions::default(),Box::new(|_|Ok(Box::new(App{threshold:4,..Default::default()}))))
}
