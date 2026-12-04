<?php
/**
 * Produces reference outputs from real WordPress functions for cms-wp's
 * tests: wpautop(), parse_blocks() and shortcode_parse_atts(). Run by
 * generate.sh (vectors step); reads /fixture/basic-site.xml.
 */
require '/wordpress/wp-load.php';

$autop_inputs = array(
	"This post was written in the classic editor.\nIt has a line break and <strong>bold text</strong>.\n\nSecond para.",
	"<ul>\n<li>One</li>\n<li>Two</li>\n</ul>\n\nAfter",
	"a\n\n<pre>x\n\n  y</pre>\n\nb",
	"<a\nhref=\"/x\">link</a>",
	"  \n ",
	"one<br><br>two",
	"<blockquote>quote\n\nmore</blockquote>",
	"<div>text</div>\nafter div",
	"<p>already</p>\nloose",
	"line<br />\nnext\n",
	"<table>\n<tr>\n<td>a</td>\n</tr>\n</table>",
	"<script>var a = 1;\n\nvar b = 2;</script>\n\ntext",
	"<figure><img src=\"x.jpg\" />\n<figcaption>cap</figcaption>\n</figure>",
	"<select>\n<option>a</option>\n<option>b</option>\n</select>",
	"text with  double  spaces\r\nand CRLF\r\n\r\nnext",
	"<hr>\nafter hr",
	"<!-- comment\nwith newline -->\n\npara",
	"[caption id=\"x\" width=\"300\"]<img src=\"a.jpg\" /> Cap[/caption]\n\nhttps://www.youtube.com/watch?v=x\n\n[gallery ids=\"1,2\"]",
);
$out = array( 'wordpress_version' => get_bloginfo( 'version' ), 'wpautop' => array(), 'parse_blocks' => array(), 'shortcode_parse_atts' => array() );
foreach ( $autop_inputs as $in ) {
	$out['wpautop'][] = array( 'input' => $in, 'output' => wpautop( $in ) );
}

$xml = simplexml_load_file( '/fixture/basic-site.xml' );
foreach ( $xml->channel->item as $item ) {
	$wp      = $item->children( 'http://wordpress.org/export/1.2/' );
	$content = (string) $item->children( 'http://purl.org/rss/1.0/modules/content/' )->encoded;
	$id      = (int) $wp->post_id;
	if ( has_blocks( $content ) ) {
		$out['parse_blocks'][] = array( 'post_id' => $id, 'input' => $content, 'output' => parse_blocks( $content ) );
	} elseif ( '' !== trim( $content ) ) {
		$out['wpautop'][] = array( 'input' => $content, 'output' => wpautop( $content ) );
	}
}
$block_inputs = array(
	"<!-- wp:paragraph --><p>never closed</p>",
	"text<!-- /wp:paragraph -->more",
	"<!-- wp:group --><div><!-- wp:paragraph --><p>x</p>",
	"<!-- wp:x {\"a\":{\"b\":\"}\"}} --><p>x</p><!-- /wp:x --><!-- wp:y {not json} /-->",
	"<!-- wp:x -->0<!-- /wp:x -->",
	"<!-- wp:a {\"k\":1 --> mid <!-- wp:b {} -->end<!-- /wp:b -->",
	"<!--wp:paragraph -->x<!-- wp:Paragraph --><!-- wp:paragraph-->",
	"<!-- wp:core/paragraph --><p>a</p><!-- /wp:core/paragraph -->",
	"<!-- wp:ns/ -->x",
	"<!-- /wp:x /-->",
);
foreach ( $block_inputs as $in ) {
	$out['parse_blocks'][] = array( 'post_id' => 0, 'input' => $in, 'output' => parse_blocks( $in ) );
}

$atts_inputs = array(
	' id="42" title="Contact form 1"',
	" ids='1,2' columns=2",
	' color="red"',
	' a = "b" c=d "positional" \'single\' bare',
	' Key="UPPER" x="a\\nb"',
	" x=\"<b>ok</b>\" y=\"<b\"",
	"\xc2\xa0nb=\"1\"",
	'',
	' /',
);
foreach ( $atts_inputs as $in ) {
	$out['shortcode_parse_atts'][] = array( 'input' => $in, 'output' => shortcode_parse_atts( $in ) );
}
file_put_contents( '/out/wp-vectors.json', json_encode( $out, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES ) );
echo "vectors done\n";
