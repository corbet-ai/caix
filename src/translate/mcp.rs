// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading the result of an MCP `tools/list` call.

use caig::ToolDef;

use super::object::{self, Object, invalid};
use super::{Context, Error};

pub(super) fn tools(mut top: Object, context: &mut Context) -> Result<Vec<ToolDef>, Error> {
    if !top.holds("tools") {
        return Err(invalid(top.at("tools"), "an array"));
    }
    let tools = object::tools(&mut top, context, tool)?;
    top.discard("_meta", context);
    // A cursor means the list goes on: it must not be taken for the whole.
    top.finish()?;
    Ok(tools)
}

fn tool(mut tool: Object, context: &mut Context, _index: usize) -> Result<ToolDef, Error> {
    let name = tool.name("name")?;
    let description = tool.optional_string("description")?.unwrap_or_default();
    let input_schema = tool
        .schema("inputSchema")?
        .ok_or_else(|| invalid(tool.at("inputSchema"), "a JSON schema object"))?;
    // Display and behaviour hints, and the shape of a result: no provider
    // shows these to a model.
    for hint in [
        "title",
        "annotations",
        "outputSchema",
        "_meta",
        "icons",
        "execution",
    ] {
        tool.discard(hint, context);
    }
    tool.finish()?;
    Ok(ToolDef {
        name,
        description,
        input_schema,
        strict: None,
    })
}
