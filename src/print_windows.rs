//! Print the preview's PDF through GDI, not a second HTML layout.

fn page_indices(count: usize, ranges: &[(u32,u32)]) -> Result<Vec<usize>,String> {
    if count==0 || ranges.iter().any(|&(a,b)|a==0 || a>b || b as usize>count) { return Err("Invalid print page range".into()); }
    Ok((0..count).filter(|i|ranges.is_empty() || ranges.iter().any(|&(a,b)|(*i+1)>=a as usize && (*i+1)<=b as usize)).collect())
}

fn fit_page(image: (u32,u32), paper: (i32,i32)) -> Option<(i32,i32,i32,i32)> {
    if image.0==0 || image.1==0 || paper.0<=0 || paper.1<=0 { return None; }
    let scale=(paper.0 as f64/image.0 as f64).min(paper.1 as f64/image.1 as f64);
    let w=(image.0 as f64*scale).round().max(1.) as i32; let h=(image.1 as f64*scale).round().max(1.) as i32;
    Some(((paper.0-w)/2,(paper.1-h)/2,w,h))
}

fn raster_scale(w: f32,h: f32) -> Option<f32> {
    if !w.is_finite() || !h.is_finite() || w<=0. || h<=0. { return None; }
    let s=(300./72f64).min((20_000_000./(w as f64*h as f64)).sqrt());
    if w as f64*s<1. || h as f64*s<1. || w as f64*s>32767. || h as f64*s>32767. { return None; }
    Some(s as f32)
}

fn bgra(bytes: &mut [u8]) { for pixel in bytes.as_chunks_mut::<4>().0 { pixel.swap(0,2); } }

#[cfg(target_os="windows")]
pub async fn run(path: std::path::PathBuf,title: String,parent: usize,cx: &mut gpui::AsyncApp) -> Result<(),String> {
    use windows::Win32::{Foundation::{GlobalFree,HWND},Graphics::Gdi::DeleteDC,UI::Controls::Dialogs::*};
    if parent==0 { return Err("Printing requires an owner window".into()); }
    let pdf=cx.background_executor().spawn(async move {
        let bytes=std::fs::read(path).map_err(|e|e.to_string())?;
        pureoffice_pdf::Pdf::open(bytes).map_err(|e|e.to_string())
    }).await?;
    if pdf.is_empty() { return Err("Cannot print an empty PDF".into()); }
    let mut ranges=[PRINTPAGERANGE::default();16];
    let mut dlg=PRINTDLGEXW { lStructSize:std::mem::size_of::<PRINTDLGEXW>() as u32,hwndOwner:HWND(parent as *mut _),Flags:PD_RETURNDC|PD_NOSELECTION|PD_NOCURRENTPAGE|PD_USEDEVMODECOPIESANDCOLLATE|PD_HIDEPRINTTOFILE,nMinPage:1,nMaxPage:pdf.len() as u32,nCopies:1,nMaxPageRanges:ranges.len() as u32,lpPageRanges:ranges.as_mut_ptr(),nStartPage:START_PAGE_GENERAL,..Default::default() };
    let result=unsafe { PrintDlgExW(&mut dlg) };
    unsafe { for h in [dlg.hDevMode,dlg.hDevNames] { if !h.is_invalid() { let _=GlobalFree(Some(h)); } } }
    if result.is_err() || dlg.dwResultAction!=PD_RESULT_PRINT {
        if !dlg.hDC.0.is_null() { unsafe { let _=DeleteDC(dlg.hDC); } }
        return result.map(|_|()).map_err(|e|e.to_string());
    }
    if dlg.hDC.0.is_null() { return Err("Printer returned no device context".into()); }
    let selected=if dlg.Flags.contains(PD_PAGENUMS) { ranges.iter().take((dlg.nPageRanges as usize).min(ranges.len())).map(|r|(r.nFromPage,r.nToPage)).collect::<Vec<_>>() } else { vec![] };
    let handle=dlg.hDC.0 as usize;
    cx.background_executor().spawn(async move { spool(handle,&pdf,&title,&selected) }).await
}

#[cfg(target_os="windows")]
fn spool(handle: usize,pdf: &pureoffice_pdf::Pdf,title: &str,ranges: &[(u32,u32)]) -> Result<(),String> {
    use windows::Win32::{Graphics::Gdi::*,Storage::Xps::*};
    use windows::core::{HSTRING,PCWSTR};
    struct Job { dc:HDC,started:bool }
    impl Drop for Job { fn drop(&mut self) { unsafe { if self.started { let _=AbortDoc(self.dc); } let _=DeleteDC(self.dc); } } }
    let mut job=Job { dc:HDC(handle as *mut _),started:false };
    let pages=page_indices(pdf.len(),ranges)?; let name=HSTRING::from(title);
    let info=DOCINFOW { cbSize:std::mem::size_of::<DOCINFOW>() as i32,lpszDocName:PCWSTR(name.as_ptr()),..Default::default() };
    unsafe {
        if StartDocW(job.dc,&info)<=0 { return Err("Printer could not start the document".into()); } job.started=true;
        let paper=(GetDeviceCaps(Some(job.dc),HORZRES),GetDeviceCaps(Some(job.dc),VERTRES));
        let _=SetStretchBltMode(job.dc,HALFTONE); let _=SetBrushOrgEx(job.dc,0,0,None);
        for ix in pages {
            let (w,h)=pdf.pages[ix]; let scale=raster_scale(w,h).ok_or("Invalid PDF page size")?;
            let mut image=pdf.render(ix,scale).ok_or("PDF page rendering failed; print job aborted")?; bgra(&mut image.rgba);
            let (x,y,w,h)=fit_page((image.width,image.height),paper).ok_or("Printer returned an invalid page size")?;
            let bitmap=BITMAPINFO { bmiHeader:BITMAPINFOHEADER { biSize:std::mem::size_of::<BITMAPINFOHEADER>() as u32,biWidth:image.width as i32,biHeight:-(image.height as i32),biPlanes:1,biBitCount:32,biCompression:BI_RGB.0,..Default::default() },..Default::default() };
            if StartPage(job.dc)<=0 { return Err("Printer could not start a page".into()); }
            let drawn=StretchDIBits(job.dc,x,y,w,h,0,0,image.width as i32,image.height as i32,Some(image.rgba.as_ptr().cast()),&bitmap,DIB_RGB_COLORS,SRCCOPY);
            if drawn<=0 || EndPage(job.dc)<=0 { return Err("Printer could not finish a page; job aborted".into()); }
        }
        if EndDoc(job.dc)<=0 { return Err("Printer could not complete the document".into()); } job.started=false;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{page_indices,fit_page,raster_scale,bgra};
    #[test]
    fn print_pdf_page_ranges_and_landscape_fit() {
        assert_eq!(page_indices(5,&[(2,4),(4,5)]).unwrap(),vec![1,2,3,4]); assert_eq!(page_indices(2,&[]).unwrap(),vec![0,1]);
        assert!(page_indices(2,&[(0,1)]).is_err()); assert!(page_indices(2,&[(1,3)]).is_err()); assert!(page_indices(2,&[(2,1)]).is_err());
        assert_eq!(fit_page((1200,600),(600,900)),Some((0,300,600,300))); assert!(fit_page((0,600),(600,900)).is_none());
        let scale=raster_scale(842.,1191.).unwrap(); assert!(842.*1191.*scale*scale<=20_000_001.); assert!(raster_scale(f32::INFINITY,10.).is_none());
        let mut pixel=[1,2,3,255]; bgra(&mut pixel); assert_eq!(pixel,[3,2,1,255]);
    }
}
