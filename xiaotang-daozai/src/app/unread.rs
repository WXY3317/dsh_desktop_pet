use super::*;

impl App {
    /// 展开后未读胶囊的出现程度：面板基本展开后从面板旁淡入。
    pub(crate) fn messenger_appear(&self)->f32 {
        if self.calendar.draft.is_some() || self.task_dialog.is_some(){return 0.0;}
        smoothstep(0.0,1.0,anim::clamp01((self.progress()-0.7)/0.3))
    }
    pub(super) fn messenger_stack_appear(&self)->f32 {1.0-smoothstep(0.04,0.30,self.progress())}
    /// 同一来源有多个账号时给图标编号（1、2…）；只有一个账号不编号。
    pub(crate) fn unread_tag(&self,i:usize)->Option<usize>{
        let unread=self.pending_messengers.get(i)?;let source=unread.source;
        if unread.unidentified(){return None;}
        let known=|u:&&Unread|u.source==source && (!source.adapter().keep_unidentified || u.pid!=0);
        let same=self.pending_messengers.iter().filter(known).count();
        (same>1).then(||self.pending_messengers[..=i].iter().filter(known).count())
    }
    pub(super) fn unread_id(&self,i:usize)->String{
        let name=self.pending_messengers[i].source.name();
        let n=self.pending_messengers[..=i].iter().filter(|u|u.source==self.pending_messengers[i].source).count();
        if n>1{format!("{name}{n}")}else{name.to_string()}
    }
    /// 展开胶囊高度：一个是圆，两个是短胶囊，三个及以上与面板等高（多出的滚动）。
    pub(super) fn unread_capsule_height(&self,panel_h:f32)->f32 {
        let n=self.unread_count();
        if n>=3 {panel_h} else {4.0+UNREAD_SLOT*n as f32}
    }
    pub(crate) fn unread_top_inset(&self)->f32 {if self.dock()==model::Dock::Top {UNREAD_GAP}else{0.0}}
    pub(super) fn unread_slot(&self,height:f32)->f32 {
        if self.unread_count()>=3 {(height-4.0)/3.0} else {UNREAD_SLOT}
    }
    pub(crate) fn pending_mail_items(&self) -> Vec<mail::Item> {
        if !self.module_on(MAIL_PAGE) || !self.settings.notifications || self.fullscreen_hidden {
            return Vec::new();
        }
        self.mail
            .pending_mails
            .iter()
            .filter_map(|(account, uid)| {
                self.mail
                    .recent
                    .iter()
                    .find(|m| {
                        m.uid == *uid
                            && m.account.eq_ignore_ascii_case(account)
                            && self.mail_seen(m, crate::mail_manage::Folder::Inbox) != Some(true)
                    })
                    .cloned()
            })
            .collect()
    }
    pub(crate) fn unread_mail_badge(&self) -> usize {
        usize::from(!self.pending_mail_items().is_empty())
    }
    pub(super) fn unread_count(&self)->usize {
        let count=self.pending_messengers.len()+self.health_badges().len()+self.unread_mail_badge();
        #[cfg(windows)]
        let count=count+self.plugin_notice_ui.item_count();
        count
    }
    /// 收起时叠放的来源图标，每个客户端各占一个。
    pub(super) fn unread_sources(&self)->Vec<Messenger>{
        let mut sources=Vec::new();
        for u in &self.pending_messengers {if !sources.contains(&u.source){sources.push(u.source);}}
        sources
    }
    /// 收起时叠放区沿胶囊方向的长度。
    pub(super) fn unread_stack_len(&self,horizontal:bool)->f32 {
        let icons=self.unread_sources().len()+self.health_badges().len()+self.unread_mail_badge();
        #[cfg(windows)]
        let icons=icons+self.plugin_notice_ui.collapsed_count();
        let icons=icons as f32;
        if icons==0.0 {0.0}else{32.0+unread_step(horizontal)*(icons-1.0)}
    }

    pub(crate) fn resident_limit(&self)->f32 {
        let limit = if self.side() {
            crate::side_dock::SIDE_H - 24.0
        } else {
            self.screen.map_or(self.horizontal_width, |screen| screen.width().min(self.horizontal_width)) - 32.0
        };
        (limit - self.unread_stack_len(!self.side())).max(1.0)
    }

    /// 并入岛体的图标与主内容共用停靠中线；展开后独立显示的胶囊自行定位。
    pub(super) fn bar_parts(&self,win:Rect,panel:Rect)->(Vec2,Option<Rect>,Option<Rect>) {
        let badge=self.messenger_badge_rect(win,panel);
        let notice=self.notice_rect(panel);
        let merged=badge.filter(|_|self.messenger_appear()<=0.02).into_iter().chain(notice);
        let body=merged.fold(panel,Rect::union);
        let bounds=self.screen.map_or(win,|screen|screen.intersect(win));
        let along=|center:f32,mid:f32,low:f32,high:f32|{
            let shift=center-mid;
            if low<=high {shift.clamp(low,high)}else{shift}
        };
        let offset=if body==panel {Vec2::ZERO} else if self.side(){
            Vec2::new(0.0,along(win.center().y,body.center().y,bounds.top()-body.top(),bounds.bottom()-body.bottom()))
        }else{
            Vec2::new(along(win.center().x,body.center().x,bounds.left()-body.left(),bounds.right()-body.right()),0.0)
        };
        (offset,badge.map(|r|r.translate(offset)),notice.map(|r|r.translate(offset)))
    }

    pub(super) fn messenger_badge_rect(&self,win:Rect,panel:Rect)->Option<Rect>{
        if self.unread_count()==0 || self.browser_minimal_active && !self.open {return None;}
        // 完整横幅已包含该来源图标。歌词模式和横幅收起后使用常驻入口。
        if !self.open && !self.compact_notices() && self.unread_count()==1 && self.pending_messengers.len()==1
            && self.notice.as_ref().and_then(|a|a.messenger())==self.pending_messengers.first().map(|u|u.source){return None;}
        if !self.open && !self.compact_notices() && self.unread_count()==1 && self.unread_mail_badge()==1
            && self.notice.as_ref().is_some_and(|a|a.title=="新邮件" || matches!(a.source,crate::extras::AlertSource::MailCode(..))){return None;}
        let bounds=self.screen.map_or(win,|screen|screen.intersect(win));
        let appear=self.messenger_appear();
        if appear>0.02 {
            // 展开：贴在面板外侧、顶端对齐的竖向胶囊；顶部停靠和左停靠在右边，右停靠在左边。
            let full=self.island_rect(win,PW,self.page_height.pos);
            // 顶部停靠时面板贴着屏幕上沿，胶囊往下让一点，圆顶不会被屏幕边切掉。
            let inset=self.unread_top_inset();
            let height=self.unread_capsule_height(full.height()-inset);
            let left=self.dock()==model::Dock::Right || !self.side() && full.right()+UNREAD_GAP+UNREAD_W>bounds.right();
            // 胶囊在展开后的中心原地显现，避免跟着岛体边缘越过终点再弹回来。
            let cx=if left {full.left()-UNREAD_GAP-UNREAD_W/2.0}else{full.right()+UNREAD_GAP+UNREAD_W/2.0};
            let center=Pos2::new(cx,full.top()+inset+height/2.0);
            return Some(Rect::from_center_size(center,Vec2::new(UNREAD_W,height)*appear));
        }
        // 极简刘海：横幅照常弹出，收起后只留细线，未读不常挂在线条上；展开岛体时在面板旁出现。
        if self.effective_minimal(){return None;}
        let scale=self.messenger_stack_appear();
        if scale<0.02 || self.open && (self.calendar.draft.is_some() || self.task_dialog.is_some()){return None;}
        let side_column=self.side() && self.notice.is_none();
        let length=self.unread_stack_len(!side_column);
        let (width,height)=if side_column {(32.0,length)}else{(length,BAR_H)};
        let (width,height)=(width*scale,height*scale);
        let (x,y)=if side_column {
            (panel.center().x-width/2.0,panel.bottom())
        }else{
            let right=panel.right()+self.notice_width.pos;
            let y=if self.notice.is_some() && !self.compact_notices(){panel.center().y-BAR_H/2.0}else{panel.top()};
            (if !self.side() || right+width<=bounds.right(){right}else{panel.left()-width},y)
        };
        Some(Rect::from_min_size(Pos2::new(x,y),Vec2::new(width,height)))
    }

    pub(super) fn mail_unread_tooltip(&self, pending: &[mail::Item]) -> String {
        if let Some(first) = pending.first() {
            let safe = self.display_mail(first);
            let header = if pending.len() > 1 {
                format!("{} 封未读邮件 · 最新：{} · {}", pending.len(), safe.from, safe.subject)
            } else {
                format!("未读邮件 · {} · {}", safe.from, safe.subject)
            };
            format!("{header}\n点击展开：可快捷标为已读、删除或查看全文")
        } else {
            "未读邮件".into()
        }
    }

    pub(crate) fn toggle_mail_side_popup(&mut self) {
        if self.pending_mail_items().is_empty() {
            self.mail.side_popup = false;
            return;
        }
        self.mail.side_popup = !self.mail.side_popup;
        if self.mail.side_popup {
            self.mail.side_popup_index = 0;
        }
    }

    pub(crate) fn open_mail_from_reminder(&mut self, account: &str, uid: u32) {
        self.clear_pending_mail(account, uid);
        self.show_page(MAIL_PAGE);
        if let Some(item) = self.mail.recent.iter().find(|m| m.uid == uid && m.account.eq_ignore_ascii_case(account)).cloned() {
            self.mail_open(&item);
        }
    }

    /// 展开后的未读胶囊：每个账号一个图标，点击跳到对应窗口；超过三个时滚轮翻看。
    pub(super) fn draw_unread_capsule(&mut self,ctx:&egui::Context,c:&Card,rect:Rect,cursor:Option<Pos2>,cmds:&mut Vec<Cmd>){
        let n=self.unread_count();
        let height=rect.height()/c.s;
        let slot=self.unread_slot(height);
        let max_scroll=(n as f32-3.0).max(0.0)*slot;
        if max_scroll>0.0 && cursor.is_some_and(|p|rect.contains(p)) {
            let delta=ctx.input(|i|i.raw_scroll_delta.y);
            self.messenger_scroll-=delta*0.5;
        }
        self.messenger_scroll=self.messenger_scroll.clamp(0.0,max_scroll);
        let c=c.faded(self.messenger_appear());
        let inner=c.clipped(0.0,2.0,UNREAD_W,height-4.0);
        let x=UNREAD_W/2.0;
        for i in 0..self.pending_messengers.len() {
            let u=self.pending_messengers[i];
            let cy=2.0+slot*(i as f32+0.5)-self.messenger_scroll;
            if cy< -slot || cy>height+slot {continue;}
            let scale=u.source.adapter().icon_scale;
            crate::extras::messenger_icon(&inner.scaled(x,cy,scale),x,cy,u.source);
            inner.circle(x+10.0,cy-9.0,2.6,Color32::from_rgb(255,72,72));
            let tag=self.unread_tag(i).map(|tag|tag.to_string()).or_else(||(u.unidentified()).then(||"?".to_string()));
            if let Some(tag)=tag{
                inner.circle(x+10.0,cy+8.5,6.0,Color32::from_gray(238));
                inner.centered_text(x+10.0,cy+8.5,&tag,8.5,W::Bold,Color32::from_gray(28),H::Center);
            }
            let name=if u.unidentified(){format!("{} · 账号未确认",u.source.name())}
                else{match self.unread_tag(i){Some(n)=>format!("{} · 账号 {n}",u.source.name()),None=>u.source.name().to_string()}};
            let button=inner.hit(0.0,cy-slot/2.0,UNREAD_W,slot,self.unread_id(i)).on_hover_text(format!("查看{name}"));
            if button.clicked(){cmds.push(Cmd::ViewMessenger(u));}
        }
        let health=self.health_badges();
        let health_offset=self.pending_messengers.len();
        let pending_mails=self.pending_mail_items();
        let mail_offset=health_offset+health.len();
        let has_mail=!pending_mails.is_empty();
        #[cfg(windows)]
        self.draw_plugin_notice_capsule(&inner, mail_offset+usize::from(has_mail), slot, height, self.messenger_scroll, UNREAD_W, cmds);
        for (i,kind) in health.into_iter().enumerate() {
            let cy=2.0+slot*((health_offset+i) as f32+0.5)-self.messenger_scroll;
            if cy< -slot || cy>height+slot {continue;}
            kind.icon(&inner,x,cy,0.8);
            inner.circle(x+10.0,cy-9.0,2.6,Color32::from_rgb(255,59,48));
            let button=crate::quota_ui::bar_tooltip(inner.hit(0.0,cy-slot/2.0,UNREAD_W,slot,kind.id().to_string()),format!("{} · 点击确认，重新计时",kind.label()));
            if button.clicked(){self.confirm_health_reminder(kind);}
        }
        if has_mail {
            let cy=2.0+slot*(mail_offset as f32+0.5)-self.messenger_scroll;
            if cy>= -slot && cy<=height+slot {
                crate::calendar_ui::source_icon(&inner,crate::calendar_ui::Source::Mail(""),x-9.5,cy-9.5,19.0);
                inner.circle(x+10.0,cy-9.0,2.6,Color32::from_rgb(255,59,48));
                if pending_mails.len()>1 {
                    let badge=if pending_mails.len()>9{"9+".to_string()}else{pending_mails.len().to_string()};
                    inner.circle(x+10.0,cy+8.5,6.0,Color32::from_gray(238));
                    inner.centered_text(x+10.0,cy+8.5,&badge,8.0,W::Bold,Color32::from_gray(28),H::Center);
                }
                let tip=self.mail_unread_tooltip(&pending_mails);
                let button=crate::quota_ui::bar_tooltip(inner.hit(0.0,cy-slot/2.0,UNREAD_W,slot,"mail-unread-capsule"),tip);
                if button.clicked(){self.toggle_mail_side_popup();}
            }
        }
        if max_scroll>0.0 {
            // 还有没露出的图标：上下边缘各一条淡淡的指示。
            let ink=paint::alpha(theme::WHITE,0.35);
            if self.messenger_scroll>0.5 {c.fill(x-6.0,4.0,12.0,2.0,1.0,ink);}
            if self.messenger_scroll<max_scroll-0.5 {c.fill(x-6.0,height-6.0,12.0,2.0,1.0,ink);}
        }
    }

    /// 收起时的未读入口：每个来源一个图标加小红点（同一来源多个账号合成一个）。只有一条时点它直接跳转，多条时展开面板挑选。
    pub(super) fn draw_unread_stack(&mut self,c:&Card,horizontal:bool,cmds:&mut Vec<Cmd>){
        let sources=self.unread_sources();
        let health=self.health_badges();
        let pending_mails=self.pending_mail_items();
        let has_mail=!pending_mails.is_empty();
        let count=self.pending_messengers.len();
        let icons=sources.len()+health.len()+usize::from(has_mail);
        #[cfg(windows)]
        let icons=icons+self.plugin_notice_ui.collapsed_count();
        let step=unread_step(horizontal);
        let at=|k:usize|if horizontal {(16.0+step*k as f32,14.0)}else{(16.0,14.0+step*k as f32)};
        for k in 0..sources.len() {
            let (x,y)=at(k);
            let scale=sources[k].adapter().collapsed_icon_scale;
            crate::extras::messenger_icon(&c.scaled(x,y,scale),x,y,sources[k]);
        }
        for (i,kind) in health.iter().enumerate(){let (x,y)=at(sources.len()+i);kind.icon(c,x,y,0.7);}
        if has_mail {
            let (x,y)=at(sources.len()+health.len());
            crate::calendar_ui::source_icon(c,crate::calendar_ui::Source::Mail(""),x-8.5,y-8.5,17.0);
        }
        // 每个来源图标右上角一个小红点，不显示数字。
        for k in 0..sources.len()+health.len()+usize::from(has_mail) {let (x,y)=at(k);c.circle(x+8.0,y-7.0,2.6,Color32::from_rgb(255,59,48));}
        let length=self.unread_stack_len(horizontal);
        let messenger_length=if icons==sources.len(){length}else{sources.len() as f32*step+if horizontal{5.0}else{3.0}};
        let (w,h)=if horizontal {(messenger_length,BAR_H)}else{(32.0,messenger_length)};
        if count==1 {
            let u=self.pending_messengers[0];
            let button=c.hit(0.0,0.0,w,h,u.source.name()).on_hover_text(format!("查看{}",u.source.name()));
            if button.clicked(){cmds.push(Cmd::ViewMessenger(u));}
        }else if count>1 {
            let button=c.hit(0.0,0.0,w,h,"messenger-stack").on_hover_text(format!("{count} 条未读 · 展开挑选"));
            if button.clicked(){self.reveal_unread();}
        }
        let health_len=health.len();
        #[cfg(windows)]
        self.draw_plugin_notice_stack(c,horizontal,sources.len()+health_len+usize::from(has_mail),step,length,cmds);
        for (i,kind) in health.into_iter().enumerate() {
            let k=sources.len()+i;
            let (x,y)=at(k);
            let start=if k==0{0.0}else{(if horizontal{x}else{y})-step/2.0};
            let end=if k+1==icons{length}else{(if horizontal{x}else{y})+step/2.0};
            let button=if horizontal{c.hit(start,0.0,end-start,BAR_H,kind.id().to_string())}else{c.hit(0.0,start,32.0,end-start,kind.id().to_string())};
            if crate::quota_ui::bar_tooltip(button,format!("{} · 点击确认，重新计时",kind.label())).clicked(){self.confirm_health_reminder(kind);}
        }
        if has_mail {
            let k=sources.len()+health_len;
            let (x,y)=at(k);
            let start=if k==0{0.0}else{(if horizontal{x}else{y})-step/2.0};
            let end=if k+1==icons{length}else{(if horizontal{x}else{y})+step/2.0};
            let button=if horizontal{c.hit(start,0.0,end-start,BAR_H,"mail-unread-stack")}else{c.hit(0.0,start,32.0,end-start,"mail-unread-stack")};
            let tip=self.mail_unread_tooltip(&pending_mails);
            if crate::quota_ui::bar_tooltip(button,tip).clicked(){self.toggle_mail_side_popup();}
        }
    }

    pub(crate) fn mail_side_popup_rect(&self, canvas: Rect, badge: Option<Rect>) -> Option<Rect> {
        if !self.mail.side_popup || self.pending_mail_items().is_empty() || self.fullscreen_hidden {
            return None;
        }
        if self.browser_minimal_active && !self.open {
            return None;
        }
        let badge = badge?;
        let (width, height) = (280.0, 100.0);
        let bounds = self.screen.map_or(canvas, |screen| screen.intersect(canvas));
        let clamp_x = |x: f32| {
            let lo = bounds.left() + 8.0;
            let hi = bounds.right() - width - 8.0;
            if lo <= hi { x.clamp(lo, hi) } else { lo }
        };
        let clamp_y = |y: f32| {
            let lo = bounds.top() + 8.0;
            let hi = bounds.bottom() - height - 8.0;
            if lo <= hi { y.clamp(lo, hi) } else { lo }
        };
        if self.open {
            // 优先放到未读胶囊外侧（右侧停靠时放到左侧），彻底避开主面板；
            // 仅在屏幕/画布极窄放不下时放到主面板下方。
            let prefer_left = self.dock() == model::Dock::Right;
            let right_fits = badge.right() + 8.0 + width <= bounds.right() - 8.0;
            let left_fits = badge.left() - 8.0 - width >= bounds.left() + 8.0;
            if !prefer_left && right_fits {
                return Some(Rect::from_min_size(Pos2::new(badge.right() + 8.0, clamp_y(badge.top())), Vec2::new(width, height)));
            }
            if prefer_left && left_fits {
                return Some(Rect::from_min_size(Pos2::new(badge.left() - 8.0 - width, clamp_y(badge.top())), Vec2::new(width, height)));
            }
            if right_fits {
                return Some(Rect::from_min_size(Pos2::new(badge.right() + 8.0, clamp_y(badge.top())), Vec2::new(width, height)));
            }
            return Some(Rect::from_min_size(Pos2::new(clamp_x(badge.right() - width), clamp_y(badge.bottom() + 8.0)), Vec2::new(width, height)));
        }
        let (x, y) = match self.dock() {
            model::Dock::Top => (clamp_x(badge.left()), clamp_y(badge.bottom() + 6.0)),
            model::Dock::Bottom => (clamp_x(badge.left()), clamp_y(badge.top() - height - 6.0)),
            model::Dock::Left => (clamp_x(badge.right() + 8.0), clamp_y(badge.top())),
            model::Dock::Right => (clamp_x(badge.left() - width - 8.0), clamp_y(badge.top())),
        };
        Some(Rect::from_min_size(Pos2::new(x, y), Vec2::new(width, height)))
    }

    pub(super) fn draw_mail_side_popup(
        &mut self,
        ctx: &egui::Context,
        layer: egui::LayerId,
        c: &Card,
        rect: Rect,
        light_skin: bool,
        keep_colors: &mut Vec<(usize, usize)>,
    ) {
        let items = self.pending_mail_items();
        if items.is_empty() {
            self.mail.side_popup = false;
            return;
        }
        let total = items.len();
        let idx = self.mail.side_popup_index.min(total - 1);
        self.mail.side_popup_index = idx;
        let raw = items[idx].clone();
        let item = self.display_mail(&raw);
        let w = rect.width();

        // 顶部标题栏：邮件彩色图标 + 计数 + 切换箭头 + 关闭按钮。
        let icon_from = crate::skin_paint::shape_count(ctx, layer);
        crate::calendar_ui::source_icon(c, crate::calendar_ui::Source::Mail(""), 12.0, 10.0, 16.0);
        keep_colors.push((icon_from, crate::skin_paint::shape_count(ctx, layer)));
        let title = if total > 1 { format!("未读邮件 {}/{total}", idx + 1) } else { "未读邮件".to_string() };
        c.centered_text(34.0, 18.0, &title, 11.0, W::Semibold, theme::WHITE, H::Left);

        if total > 1 {
            let prev = c.hit(w - 64.0, 8.0, 18.0, 18.0, "mail-side-prev").on_hover_text("上一封");
            c.centered_text(w - 55.0, 17.0, "‹", 13.0, W::Semibold, if prev.hovered() { theme::WHITE } else { theme::GRAY }, H::Center);
            if prev.clicked() {
                self.mail.side_popup_index = if idx == 0 { total - 1 } else { idx - 1 };
            }
            let next = c.hit(w - 44.0, 8.0, 18.0, 18.0, "mail-side-next").on_hover_text("下一封");
            c.centered_text(w - 35.0, 17.0, "›", 13.0, W::Semibold, if next.hovered() { theme::WHITE } else { theme::GRAY }, H::Center);
            if next.clicked() {
                self.mail.side_popup_index = (idx + 1) % total;
            }
        }
        let close = c.hit(w - 26.0, 8.0, 18.0, 18.0, "mail-side-close").on_hover_text("收起提醒卡片");
        paint::close(c, w - 17.0, 17.0, 3.2, if close.hovered() { theme::WHITE } else { theme::GRAY });
        if close.clicked() {
            self.mail.side_popup = false;
            return;
        }

        // 发件人、时间与主题：点击直接打开全文。
        let time_short = item.time.rsplit(' ').next().unwrap_or(&item.time);
        let time_w = c.text_w(time_short, 9.5, W::Regular);
        c.centered_text(12.0, 37.0, &c.fit(&item.from, 11.5, W::Semibold, (w - 32.0 - time_w).max(60.0)), 11.5, W::Semibold, theme::WHITE, H::Left);
        c.centered_text(w - 12.0, 37.0, time_short, 9.5, W::Regular, theme::GRAY, H::Right);
        c.centered_text(12.0, 54.0, &c.fit(&item.subject, 10.5, W::Regular, w - 24.0), 10.5, W::Regular, Color32::from_gray(210), H::Left);
        let open_hit = c.hit(10.0, 28.0, w - 20.0, 36.0, ("mail-side-open", &raw.account, raw.uid))
            .on_hover_text(format!("{}\n{}\n点击查看全文", item.from, item.subject));
        if open_hit.clicked() {
            self.mail.side_popup = false;
            self.mail.manage.trash_open = false;
            self.mail_open(&raw);
            self.mail_open_reader(&raw);
            return;
        }

        // 底部快捷操作：标为已读 / 删除 / 查看全文。
        let (read_r, read_c) = paint::capsule(c, 12.0, 70.0, 78.0, 22.0, "mail-side-read", Color32::from_gray(38), Color32::from_gray(54));
        read_c.centered_text(51.0, 81.0, "标为已读", 10.5, W::Semibold, theme::WHITE, H::Center);
        if read_r.on_hover_text("将这封邮件标为已读").clicked() {
            self.mail_quick_action(&raw.account, crate::mail_manage::Action::Read { uid: raw.uid, seen: true });
            return;
        }

        let (del_r, del_c) = paint::capsule(c, 96.0, 70.0, 68.0, 22.0, "mail-side-delete", Color32::from_gray(38), Color32::from_rgb(185, 48, 48));
        let del_from = crate::skin_paint::shape_count(ctx, layer);
        let del_fg = if del_r.hovered() {
            Color32::WHITE
        } else if light_skin {
            Color32::from_rgb(200, 42, 42)
        } else {
            Color32::from_rgb(255, 118, 112)
        };
        del_c.centered_text(130.0, 81.0, "删除", 10.5, W::Semibold, del_fg, H::Center);
        keep_colors.push((del_from, crate::skin_paint::shape_count(ctx, layer)));
        if del_r.on_hover_text(if self.settings.mail_sync_operations { "移到邮箱回收站" } else { "移到本机回收站" }).clicked() {
            self.mail_quick_action(&raw.account, crate::mail_manage::Action::Move { uid: raw.uid });
            return;
        }

        let (view_r, view_c) = paint::capsule(c, 170.0, 70.0, 98.0, 22.0, "mail-side-view", Color32::from_gray(46), Color32::from_gray(64));
        view_c.centered_text(219.0, 81.0, "查看全文", 10.5, W::Semibold, theme::WHITE, H::Center);
        if view_r.on_hover_text("在独立窗口阅读完整图文邮件").clicked() {
            self.mail.side_popup = false;
            self.mail.manage.trash_open = false;
            self.mail_open(&raw);
            self.mail_open_reader(&raw);
        }
    }
    /// 展开面板，让旁边的未读胶囊露出来。
    pub(crate) fn reveal_unread(&mut self){
        self.notice=None;
        self.open=true; self.forced_open_until=self.t+4.0;
        self.w.tune(OPEN_W.0,OPEN_W.1);self.h.tune(OPEN_H.0,OPEN_H.1);
        self.w.target=PW;self.h.target=self.expanded_height();
    }
}
