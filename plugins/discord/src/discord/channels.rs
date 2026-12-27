//! The configured scope and conversation channels: privacy checks, pinning to exact IDs, project categories, and names.

use super::*;

impl Discord {
    fn check_private(&self, metadata: &Value) -> Result<()> {
        let overwrites = metadata["permission_overwrites"]
            .as_array()
            .ok_or(RejectedScope(
                "Discord channel permission overwrites are missing or malformed",
            ))?;
        let mut seen = std::collections::HashSet::with_capacity(overwrites.len());
        let (mut everyone, mut owner, mut bot) = (false, false, false);
        for overwrite in overwrites {
            let id = overwrite["id"]
                .as_str()
                .filter(|id| snowflake(id))
                .ok_or(RejectedScope(
                    "Discord permission overwrite identity is malformed",
                ))?;
            let kind =
                overwrite["type"]
                    .as_u64()
                    .filter(|kind| *kind <= 1)
                    .ok_or(RejectedScope(
                        "Discord permission overwrite type is malformed",
                    ))?;
            let allow = permission_bits(&overwrite["allow"])?;
            let deny = permission_bits(&overwrite["deny"])?;
            ensure!(
                seen.insert((kind, id)) && allow & deny == 0,
                RejectedScope("Discord permission overwrites are duplicate or contradictory")
            );
            if kind == 0 && id == self.guild {
                everyone = deny & VIEW_CHANNEL != 0 && allow & VIEW_CHANNEL == 0;
            } else if kind == 1 && id == self.owner {
                owner = allow & VIEW_CHANNEL != 0 && deny & VIEW_CHANNEL == 0;
            } else if kind == 1 && id == self.bot {
                bot = allow & VIEW_CHANNEL != 0 && deny & VIEW_CHANNEL == 0;
            } else {
                ensure!(
                    allow & VIEW_CHANNEL == 0,
                    RejectedScope("Discord channel permits viewers other than the owner and bot")
                );
            }
        }
        ensure!(
            everyone && owner && bot,
            RejectedScope(
                "Discord channel must deny everyone and explicitly allow the owner and bot"
            )
        );
        Ok(())
    }

    pub(super) fn pin_scope(&self) -> Result<(Value, Value)> {
        let category = self.request("GET", &format!("/channels/{}", self.category), None, true)?;
        ensure!(
            category["id"] == self.category
                && category["guild_id"] == self.guild
                && category["type"] == 4,
            RejectedScope("Discord configured category is not the exact guild category")
        );
        self.check_private(&category)?;
        let control = self.request("GET", &format!("/channels/{}", self.channel), None, true)?;
        ensure!(
            control["id"] == self.channel
                && control["guild_id"] == self.guild
                && control["type"] == 0
                && control["parent_id"] == self.category,
            RejectedScope("Discord control channel is not the exact text channel in the category")
        );
        self.check_private(&control)?;
        Ok((category, control))
    }

    fn check_group_id(&self, id: &str) -> Result<()> {
        ensure!(
            snowflake(id) && id != self.category && id != self.channel,
            RejectedScope("Invalid Discord project category ID")
        );
        Ok(())
    }

    fn check_group(&self, metadata: &Value, id: &str) -> Result<()> {
        self.check_group_id(id)?;
        ensure!(
            metadata["id"] == id && metadata["guild_id"] == self.guild && metadata["type"] == 4,
            RejectedScope("Discord project category does not match its exact guild scope")
        );
        self.check_private(metadata)
    }

    fn pin_group(&self, id: &str) -> Result<Value> {
        self.check_group_id(id)?;
        let metadata = self.request("GET", &format!("/channels/{id}"), None, true)?;
        self.check_group(&metadata, id)?;
        Ok(metadata)
    }

    pub(super) fn check_destination(&self, destination: &Destination) -> Result<()> {
        ensure!(
            destination.channel == self.channel,
            RejectedScope("Discord destination is outside the configured control channel")
        );
        match (&destination.thread, &destination.group) {
            (None, None) => Ok(()),
            (Some(id), Some(group)) => {
                self.check_group_id(group)?;
                ensure!(
                    snowflake(id) && id != &self.channel && id != &self.category && id != group,
                    RejectedScope("Invalid Discord conversation channel ID")
                );
                Ok(())
            }
            _ => Err(
                RejectedScope("Discord destination has no exact project category binding").into(),
            ),
        }
    }

    fn check_conversation(&self, metadata: &Value, id: &str, group: &str) -> Result<()> {
        self.check_group_id(group)?;
        ensure!(
            snowflake(id)
                && id != self.channel
                && id != self.category
                && id != group
                && metadata["id"] == id
                && metadata["guild_id"] == self.guild
                && metadata["parent_id"] == group
                && metadata["type"] == 0
                && metadata["topic"] == self.ownership_topic,
            RejectedScope("Discord conversation channel does not match its exact ownership scope")
        );
        self.check_private(metadata)
    }

    pub(super) fn pin(
        &self,
        destination: &Destination,
        require_conversation: bool,
    ) -> Result<String> {
        self.pin_metadata(destination, require_conversation)?;
        Ok(destination
            .thread
            .as_ref()
            .unwrap_or(&destination.channel)
            .clone())
    }

    pub(super) fn pin_metadata(
        &self,
        destination: &Destination,
        require_conversation: bool,
    ) -> Result<Value> {
        self.check_destination(destination)?;
        ensure!(
            !require_conversation || destination.thread.is_some(),
            RejectedScope("Discord conversation operation cannot target the control channel")
        );
        let (_, control) = self.pin_scope()?;
        let Some(id) = &destination.thread else {
            return Ok(control);
        };
        let group = destination
            .group
            .as_deref()
            .expect("conversation group was checked");
        self.pin_group(group)?;
        // The router supplies recorded outbound bindings; poll filters inbound
        // IDs against that same state. A matching topic alone never adopts a channel.
        let metadata = self.request("GET", &format!("/channels/{id}"), None, true)?;
        self.check_conversation(&metadata, id, group)?;
        Ok(metadata)
    }

    /// Notes a message in a channel, so a newer one there is known to follow.
    pub(super) fn note_newest(&self, channel: &str, id: &str) {
        let Ok(id) = id.parse::<u64>() else {
            return;
        };
        let mut newest = self.newest.borrow_mut();
        let held = newest.entry(channel.to_owned()).or_insert(id);
        *held = (*held).max(id);
    }

    pub(super) fn check_message(
        &self,
        message: &Value,
        channel: &str,
        expected: Option<&str>,
    ) -> Result<String> {
        let id = message["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or(RejectedScope(
                "Discord invalid message receipt; outcome may be uncertain",
            ))?;
        ensure!(
            expected.is_none_or(|expected| id == expected)
                && message["channel_id"] == channel
                && message
                    .get("guild_id")
                    .is_none_or(|guild| guild == &self.guild)
                && message["author"]["id"] == self.bot
                && message["author"]["bot"] == true
                && message.get("webhook_id").is_none(),
            RejectedScope(
                "Discord message is not an exact bot-authored receipt; outcome may be uncertain"
            )
        );
        if expected.is_none() {
            self.note_newest(channel, id);
        }
        Ok(id.to_owned())
    }

    pub(super) fn pin_message(&self, channel: &str, id: &str) -> Result<Value> {
        ensure!(snowflake(id), RejectedScope("Invalid Discord message ID"));
        let message = self.request(
            "GET",
            &format!("/channels/{channel}/messages/{id}"),
            None,
            true,
        )?;
        self.check_message(&message, channel, Some(id))?;
        Ok(message)
    }

    /// A category named `project`, its project as people see it.
    pub(super) fn create_category(&mut self, project: &str) -> Result<String> {
        let name = category_name(project)?;
        let (category, _) = self.pin_scope()?;
        let created = self.request(
            "POST",
            &format!("/guilds/{}/channels", self.guild),
            Some(&json!({
                "name": name,
                "type": 4,
                "permission_overwrites": category["permission_overwrites"]
            })),
            true,
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord project category creation unconfirmed; not retried"))?;
        self.check_group(&created, id)?;
        // Permission overwrites are an unordered set; both lists were validated above.
        let expected = category["permission_overwrites"]
            .as_array()
            .expect("verified category");
        let returned = created["permission_overwrites"]
            .as_array()
            .expect("verified receipt");
        ensure!(
            created["name"] == name
                && returned.len() == expected.len()
                && expected
                    .iter()
                    .all(|overwrite| returned.contains(overwrite)),
            "Discord project category creation unconfirmed; not retried"
        );
        Ok(id.to_owned())
    }

    /// A project category under its project's name when `rename`, and at the
    /// top of the categories when `first` (Chats): one read, then at most one
    /// PATCH carrying both, whose receipt must keep the category's scope.
    pub(super) fn arrange_category(
        &mut self,
        id: &str,
        project: &str,
        rename: bool,
        first: bool,
    ) -> Result<()> {
        self.pin_scope()?;
        let metadata = self.pin_group(id)?;
        let mut change = serde_json::Map::new();
        if rename {
            let name = category_name(project)?;
            if metadata["name"] != name.as_str() {
                change.insert("name".into(), json!(name));
            }
        }
        if first && metadata["position"] != 0 {
            change.insert("position".into(), json!(0));
        }
        if change.is_empty() {
            return Ok(());
        }
        check_stop(&self.stop)?;
        let changed = self.request(
            "PATCH",
            &format!("/channels/{id}"),
            Some(&Value::Object(change.clone())),
            true,
        )?;
        self.check_group(&changed, id)?;
        ensure!(
            change
                .get("name")
                .is_none_or(|name| changed["name"] == *name),
            "Discord project category rename unconfirmed; not retried"
        );
        Ok(())
    }

    /// A conversation channel first in its category: one read, then a
    /// position PATCH only when it is elsewhere.
    pub(super) fn place_channel_first(&mut self, destination: &Destination) -> Result<()> {
        let metadata = self.pin_metadata(destination, true)?;
        if metadata["position"] == 0 {
            return Ok(());
        }
        check_stop(&self.stop)?;
        let channel = destination
            .thread
            .as_deref()
            .expect("conversation was pinned");
        let moved = self.request(
            "PATCH",
            &format!("/channels/{channel}"),
            Some(&json!({"position": 0})),
            true,
        )?;
        self.check_conversation(
            &moved,
            channel,
            destination.group.as_deref().expect("pinned group"),
        )
    }

    pub(super) fn create_channel(
        &mut self,
        name: &str,
        group: Option<&str>,
    ) -> Result<Destination> {
        let name = channel_name(name)?;
        let group = group.ok_or(RejectedScope(
            "Discord conversation requires a project category",
        ))?;
        self.check_group_id(group)?;
        self.pin_scope()?;
        let category = self.pin_group(group)?;
        let created = self.request(
            "POST",
            &format!("/guilds/{}/channels", self.guild),
            Some(&json!({
                "name": name,
                "type": 0,
                "parent_id": group,
                "topic": self.ownership_topic,
                "permission_overwrites": category["permission_overwrites"]
            })),
            true,
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord channel creation unconfirmed; not retried"))?;
        self.check_conversation(&created, id, group)?;
        ensure!(
            channel_name_matches(&created["name"], &name),
            "Discord channel creation name unconfirmed; not retried"
        );
        Ok(Destination {
            channel: self.channel.clone(),
            thread: Some(id.to_owned()),
            group: Some(group.to_owned()),
        })
    }

    pub(super) fn rename_channel(
        &mut self,
        destination: &Destination,
        name: &str,
    ) -> Result<RenameOutcome> {
        let name = channel_name(name)?;
        let metadata = self.pin_metadata(destination, true)?;
        if channel_name_matches(&metadata["name"], &name) {
            return Ok(RenameOutcome::Applied);
        }
        check_stop(&self.stop)?;
        let channel = destination
            .thread
            .as_deref()
            .expect("conversation was pinned");
        let renamed = match self.request(
            "PATCH",
            &format!("/channels/{channel}"),
            Some(&json!({"name": name})),
            true,
        ) {
            Ok(renamed) => renamed,
            Err(error) if error.is::<crate::Refused>() => return Err(error),
            Err(error) => {
                return Ok(match error.downcast_ref::<RateLimited>() {
                    Some(RateLimited(delay)) => RenameOutcome::Deferred(*delay),
                    None => RenameOutcome::Uncertain,
                });
            }
        };
        let confirmed = self
            .check_conversation(
                &renamed,
                channel,
                destination.group.as_deref().expect("pinned group"),
            )
            .is_ok()
            && channel_name_matches(&renamed["name"], &name);
        Ok(if confirmed {
            RenameOutcome::Applied
        } else {
            RenameOutcome::Uncertain
        })
    }

    pub(super) fn channel_renamed(
        &mut self,
        destination: &Destination,
        name: &str,
    ) -> Result<bool> {
        let name = channel_name(name)?;
        let metadata = self.pin_metadata(destination, true)?;
        Ok(channel_name_matches(&metadata["name"], &name))
    }

    pub(super) fn delete_channel(&mut self, destination: &Destination) -> Result<()> {
        // The router calls this only after exact owner /delete and confirmed agent termination.
        let channel = self.pin(destination, true)?;
        let deleted = self.request("DELETE", &format!("/channels/{channel}"), None, true)?;
        self.check_conversation(
            &deleted,
            &channel,
            destination.group.as_deref().expect("pinned group"),
        )
    }
}

fn category_name(project: &str) -> Result<String> {
    ensure!(
        !project.trim().is_empty() && !project.chars().any(char::is_control),
        "Invalid Discord project category name"
    );
    Ok(project.chars().take(100).collect())
}

pub(super) fn channel_name(value: &str) -> Result<String> {
    ensure!(
        !value.trim().is_empty()
            && value.chars().take(129).count() <= 128
            && !value.chars().any(char::is_control),
        "Invalid Discord channel name"
    );
    // Keep Unicode titles and status glyphs; normalize case and text-channel
    // separators identically for requested, existing, and returned API names.
    let (prefix, value) = value
        .strip_prefix("? ")
        .map_or(("", value), |title| ("❓-", title));
    let mut name = String::with_capacity((prefix.len() + value.len()).min(400));
    name.push_str(prefix);
    let mut count = prefix.chars().count();
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_whitespace()
            || (character.is_ascii() && !character.is_alphanumeric() && character != '_')
        {
            if name.is_empty() || name.ends_with('-') {
                continue;
            }
            name.push('-');
        } else {
            name.push(character);
        }
        count += 1;
        if count == 100 {
            break;
        }
    }
    let length = name.trim_end_matches('-').len();
    name.truncate(length);
    if name.is_empty() {
        name.push_str("conversation");
    }
    Ok(name)
}

fn channel_name_matches(value: &Value, expected: &str) -> bool {
    value.as_str().is_some_and(|actual| {
        actual.chars().take(101).count() <= 100
            && (actual == expected || channel_name(actual).is_ok_and(|name| name == expected))
    })
}

fn permission_bits(value: &Value) -> Result<u64> {
    value
        .as_str()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 20
                && value.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| RejectedScope("Discord permission bits are malformed").into())
}
